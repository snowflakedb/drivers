pub use super::arrow_parser::ArrowChunkParser;
pub use super::http_downloader::HttpChunkDownloader;
pub use super::json_parser::JsonChunkParser;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use arrow::array::{RecordBatch, RecordBatchReader};
use arrow::datatypes::{Fields, Schema, SchemaRef};
use arrow::error::ArrowError;
use futures::Stream;
use snafu::{OptionExt, ResultExt};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::error::SendError;
use tokio::task::{AbortHandle, JoinHandle};
use tracing::instrument::WithSubscriber;

use super::memory_budget::{MemoryBudget, MemoryTicket};
use super::{
    ChunkDownloadData, ChunkError, ChunkReadSnafu, MissingInitialChunkSnafu, PrefetchConfig,
    SpawnBlockingSnafu,
};
use crate::log_foreign_error;

pub trait DownloadChunk: Send + Sync + Clone + 'static {
    fn download_chunk(
        &self,
        chunk: ChunkDownloadData,
    ) -> impl Future<Output = Result<Vec<u8>, ArrowError>> + Send;
}

pub trait ParseChunk: Send + Sync + Clone + 'static {
    /// `expected_rows` is the row count advertised for the chunk, when the
    /// caller has one. A format that can lose rows without a decode error
    /// rejects a chunk that decodes to a different count.
    fn parse_chunk(
        &self,
        data: Vec<u8>,
        expected_rows: Option<i32>,
    ) -> Result<Vec<RecordBatch>, ArrowError>;
}

/// Downloads and parses one chunk, holding a `downloads` permit only while
/// downloading.
///
/// A chunk that fails to inflate or parse is downloaded and parsed once more,
/// as gosnowflake does for decode errors: the downloader's own retries cover
/// transport failures, not a body that arrived whole but damaged.
pub(super) async fn download_and_parse<P: ParseChunk>(
    downloader: &impl DownloadChunk,
    mut parser: P,
    mut data: ChunkDownloadData,
    downloads: Option<&Semaphore>,
) -> Result<Vec<RecordBatch>, ArrowError> {
    let expected_rows = data.row_count;
    let mut retry = Some(data.clone());
    // `spawn_blocking` leaves a scoped subscriber behind, and the driver's log
    // sink is one.
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    loop {
        let permit = match downloads {
            Some(downloads) => Some(
                downloads
                    .acquire()
                    .await
                    .map_err(|e| ArrowError::ExternalError(Box::new(e)))?,
            ),
            None => None,
        };
        let downloaded = downloader.download_chunk(data).await;
        drop(permit);
        let parsed = match downloaded {
            Ok(bytes) => {
                // Arrow IPC / JSON→Arrow decode is CPU-bound; run it on the blocking pool so
                // it doesn't occupy this runtime worker (result chunks are routinely multi-MB).
                let dispatch = dispatch.clone();
                // The parser rides through the closure so a second attempt
                // needs no copy of it.
                let parsed;
                (parser, parsed) = tokio::task::spawn_blocking(move || {
                    let parsed = tracing::dispatcher::with_default(&dispatch, || {
                        parser.parse_chunk(bytes, expected_rows)
                    });
                    (parser, parsed)
                })
                .await
                .map_err(|e| ArrowError::ExternalError(Box::new(e)))?;
                parsed
            }
            Err(e) if is_corrupt_body(&e) => Err(e),
            Err(e) => return Err(e),
        };
        match (parsed, retry.take()) {
            // The error is not logged: a cell that fails conversion is quoted in it.
            (Err(_), Some(again)) => {
                tracing::warn!("Result chunk failed to decode; downloading it again");
                data = again;
            }
            (parsed, _) => return parsed,
        }
    }
}

/// Whether a download failed on a raw gzip body that arrived whole and would
/// not inflate. A `Content-Encoding` the HTTP client decodes fails as a body
/// read instead, which the downloader's retry policy owns.
fn is_corrupt_body(error: &ArrowError) -> bool {
    matches!(
        error,
        ArrowError::ExternalError(source)
            if matches!(
                source.downcast_ref::<ChunkError>(),
                Some(ChunkError::ChunkDecompression { .. })
            )
    )
}

/// Channel message carrying all record batches from a single chunk.
///
/// The ticket keeps the memory reservation alive; dropping it releases
/// the bytes back to the budget. Initial (inline) batches use an empty ticket.
struct Chunk {
    batches: VecDeque<RecordBatch>,
    #[allow(dead_code)]
    ticket: MemoryTicket,
}

/// Prefetching chunk reader that downloads and parses chunks in the background.
///
/// [`Iterator`] and [`RecordBatchReader`] wait on the prefetch channel with
/// [`tokio::sync::mpsc::Receiver::blocking_recv`]. [`Stream`] waits with
/// [`tokio::sync::mpsc::Receiver::poll_recv`] and is the in-runtime consumer
/// used by the async Arrow batch fetcher. Both APIs drain the same channel, so
/// a given reader is consumed through one of them.
///
/// Dropping the reader aborts the coordinator and the chunk downloads it still
/// owns. A coordinator parked in a download or memory-budget wait is not woken
/// by dropping the channel receiver alone.
pub struct PrefetchChunkReader {
    schema: SchemaRef,
    batch_rx: tokio::sync::mpsc::Receiver<Result<Chunk, ArrowError>>,
    /// Buffered batches from the current chunk, paired with the ticket that
    /// keeps the memory reservation alive until all batches are yielded.
    current: Option<Chunk>,
    abort_handle: AbortHandle,
}

type ChunkTask = AbortOnDrop<Result<Chunk, ArrowError>>;
pub(crate) type InitialChunkTask = JoinHandle<Result<(SchemaRef, Vec<RecordBatch>), ChunkError>>;

/// Aborts the task on drop. [`JoinHandle`]'s own drop detaches it, which leaves
/// a chunk download running after the prefetch that spawned it is gone.
struct AbortOnDrop<T> {
    handle: JoinHandle<T>,
}

impl<T> AbortOnDrop<T> {
    fn new(handle: JoinHandle<T>) -> Self {
        Self { handle }
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.get_mut().handle).poll(cx)
    }
}

impl PrefetchChunkReader {
    /// Starts background download and parse and returns the reader plus an
    /// [`AbortHandle`] for the coordinator task. Dropping the reader aborts
    /// that task, and so does aborting the returned handle. The async batch
    /// fetcher keeps the handle and aborts it on drop.
    pub async fn open<D: DownloadChunk, P: ParseChunk>(
        initial: Option<InitialChunkTask>,
        chunks: VecDeque<ChunkDownloadData>,
        downloader: D,
        parser: P,
        config: &PrefetchConfig,
    ) -> Result<(Self, AbortHandle), ChunkError> {
        let initial = initial.map(AbortOnDrop::new);
        let prefetch_concurrency = config.prefetch_threads.max(1);
        let (tx, rx) = tokio::sync::mpsc::channel(prefetch_concurrency);
        let mut pipeline = ChunkPipeline::new(
            downloader,
            parser,
            chunks,
            prefetch_concurrency,
            config.memory_limit_mb,
        );
        pipeline.fill().await;

        let (schema, head_chunk) = match initial {
            Some(initial_chunk_task) => {
                let (schema, batches) = initial_chunk_task.await.context(SpawnBlockingSnafu)??;
                let chunk = if batches.is_empty() {
                    None
                } else {
                    Some(Chunk {
                        batches: VecDeque::from(batches),
                        ticket: MemoryTicket::empty(),
                    })
                };
                (schema, chunk)
            }
            None => {
                let task = pipeline.next_task().context(MissingInitialChunkSnafu)?;
                let chunk = task
                    .await
                    .context(SpawnBlockingSnafu)?
                    .context(ChunkReadSnafu)?;
                let schema = chunk
                    .batches
                    .front()
                    .map(RecordBatch::schema)
                    .unwrap_or_else(|| Arc::new(Schema::new(Fields::empty())));
                (schema, Some(chunk))
            }
        };

        let join = tokio::spawn(
            async move {
                if let Some(chunk) = head_chunk {
                    send_result(&tx, Ok(chunk)).await?;
                }
                pipeline.drain(&tx).await
            }
            .with_current_subscriber(),
        );
        let abort_handle = join.abort_handle();

        Ok((
            Self {
                schema,
                batch_rx: rx,
                current: None,
                abort_handle: abort_handle.clone(),
            },
            abort_handle,
        ))
    }
}

impl Drop for PrefetchChunkReader {
    fn drop(&mut self) {
        self.abort_handle.abort();
    }
}

async fn send_result(
    tx: &tokio::sync::mpsc::Sender<Result<Chunk, ArrowError>>,
    msg: Result<Chunk, ArrowError>,
) -> Result<(), SendError<Result<Chunk, ArrowError>>> {
    if let Err(e) = tx.send(msg).await {
        log_foreign_error!(e, "Failed to send result to channel");
        return Err(e);
    }
    Ok(())
}

struct ChunkPipeline<D, P> {
    downloader: D,
    parser: P,
    pending: VecDeque<ChunkDownloadData>,
    tasks: VecDeque<ChunkTask>,
    /// Twice the download concurrency, so a freed download slot goes to the
    /// next queued chunk without waiting for the head.
    window: usize,
    budget: MemoryBudget,
    /// Slots go to tasks in the order they first poll, not spawn order, so on a
    /// multi-threaded runtime a later chunk can occasionally start before the
    /// head, delaying it by at most one download round.
    downloads: Arc<Semaphore>,
}

impl<D: DownloadChunk, P: ParseChunk> ChunkPipeline<D, P> {
    fn new(
        downloader: D,
        parser: P,
        pending: VecDeque<ChunkDownloadData>,
        concurrency: usize,
        memory_limit_mb: u32,
    ) -> Self {
        Self {
            downloader,
            parser,
            pending,
            tasks: VecDeque::new(),
            window: concurrency * 2,
            budget: MemoryBudget::new(memory_limit_mb),
            downloads: Arc::new(Semaphore::new(concurrency)),
        }
    }

    fn next_task(&mut self) -> Option<ChunkTask> {
        self.tasks.pop_front()
    }

    /// Spawn download+parse tasks from the front of `pending` until the window is full.
    ///
    /// Budget is awaited only when no task is queued: queued tasks may hold
    /// tickets that are released only after they are sent, so waiting behind
    /// them would deadlock.
    async fn fill(&mut self) {
        while self.tasks.len() < self.window {
            let Some(data) = self.pending.pop_front() else {
                break;
            };
            let mb = data.estimated_memory_mb();
            let ticket = if self.tasks.is_empty() {
                self.budget.acquire(mb).await
            } else if let Some(ticket) = self.budget.try_acquire(mb) {
                ticket
            } else {
                self.pending.push_front(data);
                break;
            };
            self.tasks.push_back(AbortOnDrop::new(tokio::spawn(
                get_chunk(
                    self.downloader.clone(),
                    self.parser.clone(),
                    data,
                    ticket,
                    self.downloads.clone(),
                )
                .with_current_subscriber(),
            )));
        }
    }

    /// Await tasks in order, send results, and refill the window after each completion.
    async fn drain(
        &mut self,
        tx: &tokio::sync::mpsc::Sender<Result<Chunk, ArrowError>>,
    ) -> Result<(), SendError<Result<Chunk, ArrowError>>> {
        while let Some(task) = self.next_task() {
            let result = task
                .await
                .unwrap_or_else(|e| Err(ArrowError::ExternalError(Box::new(e))));
            let is_err = result.is_err();
            send_result(tx, result).await?;
            if is_err {
                return Ok(());
            }
            self.fill().await;
        }
        Ok(())
    }
}

async fn get_chunk(
    downloader: impl DownloadChunk,
    parser: impl ParseChunk,
    data: ChunkDownloadData,
    ticket: MemoryTicket,
    downloads: Arc<Semaphore>,
) -> Result<Chunk, ArrowError> {
    let batches = download_and_parse(&downloader, parser, data, Some(&downloads)).await?;
    Ok(Chunk {
        batches: batches.into(),
        ticket,
    })
}

/// # Panics
///
/// [`Iterator::next`] panics when the calling thread is inside a Tokio runtime.
impl Iterator for PrefetchChunkReader {
    type Item = Result<RecordBatch, ArrowError>;

    #[tracing::instrument(
        name = "core_batch_wait",
        target = "sf_core::perf",
        level = "trace",
        skip_all
    )]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(batch) = pop_current_batch(&mut self.current) {
                return Some(Ok(batch));
            }
            match take_channel_chunk(self.batch_rx.blocking_recv()) {
                Ok(Some(chunk)) => self.current = Some(chunk),
                Ok(None) => return None,
                Err(e) => return Some(Err(e)),
            }
        }
    }
}

impl RecordBatchReader for PrefetchChunkReader {
    fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }
}

impl Stream for PrefetchChunkReader {
    type Item = Result<RecordBatch, ArrowError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(batch) = pop_current_batch(&mut this.current) {
                return Poll::Ready(Some(Ok(batch)));
            }
            match this.batch_rx.poll_recv(cx) {
                Poll::Ready(msg) => match take_channel_chunk(msg) {
                    Ok(Some(chunk)) => this.current = Some(chunk),
                    Ok(None) => return Poll::Ready(None),
                    Err(e) => return Poll::Ready(Some(Err(e))),
                },
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

fn pop_current_batch(current: &mut Option<Chunk>) -> Option<RecordBatch> {
    let chunk = current.as_mut()?;
    if let Some(batch) = chunk.batches.pop_front() {
        return Some(batch);
    }
    *current = None;
    None
}

fn take_channel_chunk(msg: Option<Result<Chunk, ArrowError>>) -> Result<Option<Chunk>, ArrowError> {
    match msg {
        Some(Ok(chunk)) => Ok(Some(chunk)),
        Some(Err(e)) => Err(e),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    #[derive(Clone, Default)]
    struct DelayedDownloader {
        state: Arc<Mutex<DownloadState>>,
    }

    #[derive(Default)]
    struct DownloadState {
        active: usize,
        max_active: usize,
        finished: Vec<usize>,
    }

    impl DownloadChunk for DelayedDownloader {
        async fn download_chunk(&self, chunk: ChunkDownloadData) -> Result<Vec<u8>, ArrowError> {
            let index: usize = chunk.url.parse().unwrap();
            {
                let mut state = self.state.lock().unwrap();
                state.active += 1;
                state.max_active = state.max_active.max(state.active);
            }
            let delay = if index == 0 { 100 } else { 10 };
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let mut state = self.state.lock().unwrap();
            state.active -= 1;
            state.finished.push(index);
            Ok(Vec::new())
        }
    }

    #[derive(Clone)]
    struct EmptyParser;

    impl ParseChunk for EmptyParser {
        fn parse_chunk(
            &self,
            _data: Vec<u8>,
            _expected_rows: Option<i32>,
        ) -> Result<Vec<RecordBatch>, ArrowError> {
            Ok(Vec::new())
        }
    }

    fn chunk(index: usize) -> ChunkDownloadData {
        ChunkDownloadData {
            url: index.to_string(),
            row_count: Some(1),
            uncompressed_size: 1,
            compressed_size: 1,
            headers: HashMap::new(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn slow_head_chunk_does_not_idle_the_other_download_slots() {
        let downloader = DelayedDownloader::default();
        let config = PrefetchConfig {
            prefetch_threads: 2,
            memory_limit_mb: 0,
            ..PrefetchConfig::default()
        };

        let (reader, _abort) = PrefetchChunkReader::open(
            None,
            (0..6).map(chunk).collect(),
            downloader.clone(),
            EmptyParser,
            &config,
        )
        .await
        .unwrap();
        drop(reader);

        let state = downloader.state.lock().unwrap();
        assert_eq!(state.finished.first(), Some(&1));
        let head = state.finished.iter().position(|&i| i == 0).unwrap();
        assert!(
            head >= 3,
            "chunks 1..=3 download while chunk 0 is in flight: {:?}",
            state.finished
        );
        assert_eq!(state.max_active, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn window_deeper_than_memory_budget_respects_budget() {
        let downloader = DelayedDownloader::default();
        let config = PrefetchConfig {
            prefetch_threads: 2,
            memory_limit_mb: 2,
            ..PrefetchConfig::default()
        };

        let (mut reader, _abort) = tokio::time::timeout(
            Duration::from_secs(10),
            PrefetchChunkReader::open(
                None,
                (0..6).map(chunk).collect(),
                downloader.clone(),
                EmptyParser,
                &config,
            ),
        )
        .await
        .expect("open must not wait for budget held by unconsumed chunks")
        .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(downloader.state.lock().unwrap().finished.len(), 2);

        tokio::time::timeout(Duration::from_secs(10), async {
            while futures::StreamExt::next(&mut reader).await.is_some() {}
        })
        .await
        .expect("all chunks arrive once consumed");
        assert_eq!(downloader.state.lock().unwrap().finished.len(), 6);
    }
}
