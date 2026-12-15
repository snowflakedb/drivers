use std::time::Duration;

use arrow::error::ArrowError;
use reqwest::Client;

use super::prefetch::DownloadChunk;
use super::{ChunkDownloadData, get_chunk_data_from_attempt};
use crate::config::retry::RetryPolicy;

#[derive(Clone)]
pub struct HttpChunkDownloader {
    pub client: Client,
    pub read_timeout: Option<Duration>,
    pub retry_policy: RetryPolicy,
}

impl DownloadChunk for HttpChunkDownloader {
    #[tracing::instrument(
        name = "core_chunk_download",
        target = "sf_core::perf",
        level = "trace",
        skip_all
    )]
    async fn download_chunk(&self, chunk: ChunkDownloadData) -> Result<Vec<u8>, ArrowError> {
        self.download_chunk_attempt(chunk, 1).await.0
    }

    async fn download_chunk_attempt(
        &self,
        chunk: ChunkDownloadData,
        first_attempt: u32,
    ) -> (Result<Vec<u8>, ArrowError>, Option<u32>) {
        let (downloaded, attempt) = get_chunk_data_from_attempt(
            self.client.clone(),
            chunk,
            self.read_timeout,
            &self.retry_policy,
            first_attempt,
        )
        .await;
        (
            downloaded.map_err(|e| ArrowError::ExternalError(Box::new(e))),
            (attempt < self.retry_policy.max_attempts).then_some(attempt + 1),
        )
    }
}
