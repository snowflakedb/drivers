use std::time::Duration;

use arrow::error::ArrowError;
use reqwest::Client;

use super::prefetch::DownloadChunk;
use super::{ChunkDownloadData, backoff_after, get_chunk_data_from_attempt};
use crate::config::retry::RetryPolicy;

#[derive(Clone)]
pub struct HttpChunkDownloader {
    pub client: Client,
    pub read_timeout: Option<Duration>,
    pub retry_policy: RetryPolicy,
}

impl DownloadChunk for HttpChunkDownloader {
    async fn download_chunk(&self, chunk: ChunkDownloadData) -> Result<Vec<u8>, ArrowError> {
        self.download_chunk_attempt(&chunk, 0).await.0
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
        spent: u32,
    ) -> (Result<Vec<u8>, ArrowError>, Option<u32>) {
        let (downloaded, requests) = get_chunk_data_from_attempt(
            self.client.clone(),
            chunk,
            self.read_timeout,
            &self.retry_policy,
            spent,
        )
        .await;
        (
            downloaded.map_err(|e| ArrowError::ExternalError(Box::new(e))),
            (requests < self.retry_policy.max_attempts).then_some(requests),
        )
    }

    fn damaged_body_retry_delay(&self, requests: u32) -> Duration {
        let (_, delay_ms) = backoff_after(requests.max(1), &self.retry_policy.backoff);
        Duration::from_millis(delay_ms as u64)
    }
}
