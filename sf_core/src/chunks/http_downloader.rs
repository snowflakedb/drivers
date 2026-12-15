use std::time::Duration;

use arrow::error::ArrowError;
use reqwest::Client;

use super::prefetch::{ChunkRetryState, DownloadChunk};
use super::{ChunkDownloadData, get_chunk_data_from_attempt};
use crate::config::retry::RetryPolicy;
use crate::http::retry::next_delay_ms;

#[derive(Clone)]
pub struct HttpChunkDownloader {
    pub client: Client,
    pub read_timeout: Option<Duration>,
    pub retry_policy: RetryPolicy,
}

impl DownloadChunk for HttpChunkDownloader {
    async fn download_chunk(&self, chunk: ChunkDownloadData) -> Result<Vec<u8>, ArrowError> {
        self.download_chunk_attempt(&chunk, &mut ChunkRetryState::default())
            .await
    }

    #[tracing::instrument(
        name = "core_chunk_download",
        target = "sf_core::perf",
        level = "trace",
        skip_all
    )]
    async fn download_chunk_attempt(
        &self,
        chunk: &ChunkDownloadData,
        retries: &mut ChunkRetryState,
    ) -> Result<Vec<u8>, ArrowError> {
        get_chunk_data_from_attempt(
            self.client.clone(),
            chunk,
            self.read_timeout,
            &self.retry_policy,
            retries,
        )
        .await
        .map_err(|e| ArrowError::ExternalError(Box::new(e)))
    }

    fn damaged_body_retry_delay(&self, retries: &mut ChunkRetryState) -> Option<Duration> {
        if retries.requests >= self.retry_policy.max_attempts {
            return None;
        }
        let backoff = &self.retry_policy.backoff;
        let mut state_ms = retries
            .backoff_ms
            .unwrap_or(backoff.base.as_millis() as f64);
        let delay_ms = next_delay_ms(&mut state_ms, backoff);
        retries.backoff_ms = Some(state_ms);
        Some(Duration::from_millis(delay_ms as u64))
    }
}
