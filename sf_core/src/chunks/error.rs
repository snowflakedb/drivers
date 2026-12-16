use arrow::error::ArrowError;
use snafu::{Location, Snafu};

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(visibility(pub(crate)))]
pub enum ChunkError {
    #[snafu(display("Invalid header name for {key}"))]
    HeaderName {
        key: String,
        source: reqwest::header::InvalidHeaderName,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid header value for {key}"))]
    HeaderValue {
        key: String,
        source: reqwest::header::InvalidHeaderValue,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "Failed to communicate with Snowflake to get chunk data: {}",
        transport_error_detail(source)
    ))]
    Communication {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "Result chunk download timed out: no data received for {read_timeout:?}. \
         Check your network connection or proxy, or increase chunk_download_read_timeout"
    ))]
    ChunkReadTimeout {
        read_timeout: std::time::Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Snowflake responded with non-successful HTTP status"))]
    UnsuccessfulHttpStatusCode {
        status: reqwest::StatusCode,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to read chunk data"))]
    ChunkRead {
        source: ArrowError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to encode chunk as Arrow IPC"))]
    ArrowIpcEncode {
        source: ArrowError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to decode base64 data"))]
    Base64Decode {
        source: base64::DecodeError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to decompress gzip chunk data"))]
    ChunkDecompression {
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Chunk of {size} bytes exceeds the {max_size} byte limit"))]
    ChunkTooLarge {
        size: u64,
        max_size: usize,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Out of memory while allocating {size} bytes for a result chunk"))]
    ChunkAllocation {
        size: u64,
        source: std::collections::TryReserveError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Background chunk-decompression task failed to join"))]
    SpawnBlocking {
        source: tokio::task::JoinError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("No initial inline data and no remote chunks available to derive schema"))]
    MissingInitialChunk {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Server response contained more than one inline chunk; expected at most one"))]
    MultipleInlineChunks {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Chunk pipeline abandoned after an earlier chunk error"))]
    AbandonedPipeline {
        #[snafu(implicit)]
        location: Location,
    },
}

/// `reqwest::Error`'s own message names only the error category, so the
/// causes it wraps (TLS, connection reset, EOF) are appended here. Wrappers
/// display only the outermost message.
fn transport_error_detail(error: &reqwest::Error) -> String {
    let mut messages = vec![error.to_string()];
    let mut current = std::error::Error::source(error);
    while let Some(cause) = current {
        let message = cause.to_string();
        if messages.last() != Some(&message) {
            messages.push(message);
        }
        current = cause.source();
    }
    messages.join(": ")
}
