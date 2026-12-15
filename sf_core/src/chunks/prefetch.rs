pub use super::arrow_parser::ArrowChunkParser;
pub use super::http_downloader::HttpChunkDownloader;
pub use super::json_parser::JsonChunkParser;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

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

    /// Downloads a chunk whose earlier requests are recorded in `retries`, and
    /// records its own there.
    fn download_chunk_attempt(
        &self,
        chunk: &ChunkDownloadData,
        retries: &mut ChunkRetryState,
    ) -> impl Future<Output = Result<Vec<u8>, ArrowError>> + Send {
        async move {
            retries.requests += 1;
            self.download_chunk(chunk.clone()).await
        }
    }

    /// How long to wait before downloading again after a damaged body, or
    /// `None` when the chunk's retry budget is used up.
    fn damaged_body_retry_delay(&self, _retries: &mut ChunkRetryState) -> Option<Duration> {
        Some(Duration::ZERO)
    }
}

/// What the downloads of one chunk have used of its retry policy so far.
#[derive(Default)]
pub struct ChunkRetryState {
    /// Requests issued for the chunk.
    pub(super) requests: u32,
    /// The backoff state the last delay left, so the next delay continues the
    /// sequence. Jittered policies derive each delay from the one before, so
    /// it cannot be rebuilt from the request count.
    pub(super) backoff_ms: Option<f64>,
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
/// A chunk whose body arrived whole but damaged is downloaded and parsed once
/// more, as gosnowflake does for decode errors: the downloader's own retries
/// cover transport failures only. An error the same bytes would raise again,
/// such as a value its column cannot hold, is not worth a second download.
pub(super) async fn download_and_parse<P: ParseChunk>(
    downloader: &impl DownloadChunk,
    mut parser: P,
    data: ChunkDownloadData,
    downloads: Option<&Semaphore>,
) -> Result<Vec<RecordBatch>, ArrowError> {
    let expected_rows = data.row_count;
    // No body can hold a negative number of rows, so neither download would pass.
    if expected_rows.is_some_and(|rows| rows < 0) {
        return Err(ArrowError::InvalidArgumentError(
            "result chunk has a negative row count".to_string(),
        ));
    }
    let mut retries = ChunkRetryState::default();
    let mut first_failure = None;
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
        let downloaded = downloader.download_chunk_attempt(&data, &mut retries).await;
        drop(permit);
        let parsed = match downloaded {
            Ok(bytes) => {
                // Arrow IPC / JSON→Arrow decode is CPU-bound; run it on the blocking pool so
                // it doesn't occupy this runtime worker (result chunks are routinely multi-MB).
                let dispatch = dispatch.clone();
                // The parser comes back with the result: a retry needs it
                // again, and cloning it copies every column's metadata.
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
            Err(e) if damaged_body_kind(&e).is_some() => Err(e),
            // A second download that fails outright says nothing about the
            // body; the decode failure that asked for it is the cause.
            Err(e) => return Err(first_failure.unwrap_or(e)),
        };
        let error = match parsed {
            Err(e) if first_failure.is_none() && damaged_body_kind(&e).is_some() => e,
            parsed => return parsed,
        };
        let Some(delay) = downloader.damaged_body_retry_delay(&mut retries) else {
            return Err(error);
        };
        // Only the kind is logged: a cell that fails conversion is quoted in
        // the error.
        tracing::debug!(
            kind = damaged_body_kind(&error),
            "Result chunk failed to decode; downloading it again"
        );
        first_failure = Some(error);
        // The download permit is already released, so the wait does not hold
        // up other chunks.
        tokio::time::sleep(delay).await;
    }
}

/// Names the failure when it is one a damaged body causes: a body that does
/// not inflate, or does not parse as its format.
fn damaged_body_kind(error: &ArrowError) -> Option<&'static str> {
    match error {
        ArrowError::JsonError(_) => Some("json"),
        ArrowError::IpcError(_) => Some("ipc"),
        ArrowError::ParseError(_) => Some("parse"),
        ArrowError::ExternalError(source)
            if matches!(
                source.downcast_ref::<ChunkError>(),
                Some(ChunkError::ChunkDecompression { .. })
            ) =>
        {
            Some("decompression")
        }
        _ => None,
    }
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
        // ChunkPipeline already buffers 2 * prefetch_threads chunks in flight; a single
        // channel slot is enough to hand off the next ready chunk without stacking a
        // second buffer in front of the consumer.
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut pipeline = ChunkPipeline::new(
            downloader,
            parser,
            chunks,
            config.prefetch_threads.max(1),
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

    type Download = Result<Vec<u8>, String>;

    /// Hands out one scripted download result per call and counts the calls.
    #[derive(Clone)]
    struct ScriptedDownloader {
        results: Arc<Mutex<Vec<Download>>>,
        calls: Arc<Mutex<usize>>,
        retry_delay: Duration,
    }

    impl ScriptedDownloader {
        fn new(results: Vec<Download>) -> Self {
            Self {
                results: Arc::new(Mutex::new(results)),
                calls: Arc::default(),
                retry_delay: Duration::ZERO,
            }
        }
    }

    impl DownloadChunk for ScriptedDownloader {
        async fn download_chunk(&self, _chunk: ChunkDownloadData) -> Result<Vec<u8>, ArrowError> {
            *self.calls.lock().unwrap() += 1;
            self.results
                .lock()
                .unwrap()
                .remove(0)
                .map_err(|message| ArrowError::ExternalError(message.into()))
        }

        fn damaged_body_retry_delay(&self, _retries: &mut ChunkRetryState) -> Option<Duration> {
            Some(self.retry_delay)
        }
    }

    /// Records the `replaced_rows` field of each replacement warning.
    struct CaptureEvents(Arc<Mutex<Vec<Option<u64>>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureEvents {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            #[derive(Default)]
            struct Fields(String, Option<u64>);
            impl tracing::field::Visit for Fields {
                fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
                    if field.name() == "replaced_rows" {
                        self.1 = Some(value);
                    }
                }
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut fields = Fields::default();
            event.record(&mut fields);
            if fields.0.starts_with("Replaced invalid UTF-8") {
                self.0.lock().unwrap().push(fields.1);
            }
        }
    }

    /// The subscriber here is scoped to the test's thread, so the warning only
    /// arrives if the parse on the blocking pool is run under it.
    #[tokio::test]
    async fn replacement_warning_reaches_the_scoped_subscriber_for_accepted_chunks_only() {
        use tracing_subscriber::layer::SubscriberExt;

        let events = Arc::new(Mutex::new(Vec::new()));
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(CaptureEvents(events.clone())),
        );
        let warnings = || std::mem::take(&mut *events.lock().unwrap());
        let parser = crate::chunks::JsonChunkParser {
            row_types: vec![crate::query_types::RowType::text("t", true, 64, 256)],
        };
        let rows = |row_count| ChunkDownloadData {
            row_count: Some(row_count),
            ..chunk(0)
        };

        // Three damaged bytes in two of three rows: one warning, counting rows.
        let accepted = b"[\"a\xff\xfe\"],[\"ok\"],[\"\xff\"]".to_vec();
        let downloader = ScriptedDownloader::new(vec![Ok(accepted)]);
        download_and_parse(&downloader, parser.clone(), rows(3), None)
            .await
            .unwrap();
        assert_eq!(warnings(), [Some(2)]);

        // A body that is rejected says nothing about values the caller never sees.
        let rejected = b"[\"a\xff\"],[\"cut".to_vec();
        let clean = br#"["a"],["b"]"#.to_vec();
        let downloader = ScriptedDownloader::new(vec![Ok(rejected), Ok(clean)]);
        download_and_parse(&downloader, parser, rows(2), None)
            .await
            .unwrap();
        assert_eq!(warnings(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_download_waits_for_the_downloader_backoff() {
        let parser = crate::chunks::JsonChunkParser {
            row_types: vec![crate::query_types::RowType::text("t", true, 64, 256)],
        };
        let downloader = ScriptedDownloader {
            retry_delay: Duration::from_secs(2),
            ..ScriptedDownloader::new(vec![Ok(br#"["1"#.to_vec()), Ok(br#"["1"]"#.to_vec())])
        };
        let started = tokio::time::Instant::now();
        download_and_parse(&downloader, parser, chunk(0), None)
            .await
            .unwrap();
        assert_eq!(started.elapsed(), Duration::from_secs(2));
    }

    #[tokio::test]
    async fn only_a_damaged_body_is_downloaded_again() {
        let parser = crate::chunks::JsonChunkParser {
            row_types: vec![crate::query_types::RowType::fixed("n", true, 10, 0)],
        };
        let not_a_number = "[\"1\u{e9}\"]".as_bytes().to_vec();
        let truncated = br#"["1"#.to_vec();
        let good = br#"["1"]"#.to_vec();
        // (downloads, expected download count, expected error or success)
        for (script, downloads, error) in [
            // The same bytes would fail the same way.
            (
                vec![Ok(not_a_number), Ok(good.clone())],
                1,
                Some("Invalid argument error: invalid digit in numeric value: \"1\u{e9}\""),
            ),
            (vec![Ok(truncated.clone()), Ok(good.clone())], 2, None),
            // The decode failure is the cause, not the download that followed it.
            (
                vec![Ok(truncated), Err("403 Forbidden".to_string())],
                2,
                Some("Json error: Malformed JSON chunk: truncated row"),
            ),
        ] {
            let downloader = ScriptedDownloader::new(script);
            let result = download_and_parse(&downloader, parser.clone(), chunk(0), None).await;
            assert_eq!(*downloader.calls.lock().unwrap(), downloads);
            assert_eq!(
                result.as_ref().err().map(ToString::to_string).as_deref(),
                error
            );
        }
    }

    /// A stream that frames correctly but fails array validation is a damaged
    /// body too.
    #[tokio::test]
    async fn arrow_body_with_damaged_array_data_is_downloaded_again() {
        use arrow::array::{ArrayRef, StringArray};

        let batch = RecordBatch::try_from_iter([(
            "t",
            Arc::new(StringArray::from(vec!["ab", "cd"])) as ArrayRef,
        )])
        .unwrap();
        let mut good = Vec::new();
        {
            let mut writer =
                arrow_ipc::writer::StreamWriter::try_new(&mut good, &batch.schema()).unwrap();
            writer.write(&batch).unwrap();
            writer.finish().unwrap();
        }
        // Offsets 0, 2, 4: point the last one past the four value bytes.
        let offsets = [0i32, 2, 4].map(i32::to_le_bytes).concat();
        let at = good
            .windows(offsets.len())
            .position(|window| window == offsets)
            .expect("the offsets buffer should be in the stream");
        let mut damaged = good.clone();
        damaged[at + 8] = 100;
        let error = crate::chunks::ArrowChunkParser
            .parse_chunk(damaged.clone(), None)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("Ipc error: Invalid array data: "),
            "{error}"
        );

        let downloader = ScriptedDownloader::new(vec![Ok(damaged), Ok(good)]);
        let data = ChunkDownloadData {
            row_count: Some(2),
            ..chunk(0)
        };
        let batches = download_and_parse(&downloader, crate::chunks::ArrowChunkParser, data, None)
            .await
            .unwrap();
        assert_eq!(batches, std::slice::from_ref(&batch));
        assert_eq!(*downloader.calls.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn chunk_metadata_no_body_can_satisfy_is_not_downloaded_twice() {
        let row = br#"["1"]"#.to_vec();
        let downloader = ScriptedDownloader::new(vec![Ok(row.clone()), Ok(row.clone())]);
        let no_columns = crate::chunks::JsonChunkParser { row_types: vec![] };
        let error = download_and_parse(&downloader, no_columns, chunk(0), None)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid argument error: JSON chunk has data but no column metadata"
        );
        assert_eq!(*downloader.calls.lock().unwrap(), 1);

        let downloader = ScriptedDownloader::new(vec![Ok(row)]);
        let negative = ChunkDownloadData {
            row_count: Some(-1),
            ..chunk(0)
        };
        let error = download_and_parse(&downloader, EmptyParser, negative, None)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid argument error: result chunk has a negative row count"
        );
        assert_eq!(*downloader.calls.lock().unwrap(), 0);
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

    #[tokio::test(start_paused = true)]
    async fn stalled_consumer_bounds_prefetched_chunks_to_pipeline_window() {
        let downloader = DelayedDownloader::default();
        let config = PrefetchConfig {
            prefetch_threads: 4,
            memory_limit_mb: 0,
            ..PrefetchConfig::default()
        };

        let (_reader, _abort) = PrefetchChunkReader::open(
            None,
            (0..20).map(chunk).collect(),
            downloader.clone(),
            EmptyParser,
            &config,
        )
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(downloader.state.lock().unwrap().finished.len(), 8);
    }
}
