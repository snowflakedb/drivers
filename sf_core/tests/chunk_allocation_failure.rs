use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use flate2::Compression;
use flate2::write::GzEncoder;
use reqwest::Client;
use sf_core::chunks::{ChunkDownloadData, ChunkError, get_chunk_data, single_chunk_reader};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const MB: usize = 1024 * 1024;
const SINGLE_ALLOCATION_LIMIT: usize = 40 * MB;

static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct LimitedAllocator;

#[global_allocator]
static ALLOCATOR: LimitedAllocator = LimitedAllocator;

// SAFETY: every method forwards to `System` with the arguments it received, or returns null, which `GlobalAlloc` allows for a failed allocation.
unsafe impl GlobalAlloc for LimitedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() > LIMIT.load(Ordering::Relaxed) {
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.size() > LIMIT.load(Ordering::Relaxed) {
            return std::ptr::null_mut();
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > LIMIT.load(Ordering::Relaxed) {
            return std::ptr::null_mut();
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

async fn serve_gzip(compressed: Vec<u8>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Encoding", "gzip")
                .set_body_bytes(compressed),
        )
        .mount(&server)
        .await;
    server
}

fn chunk_of(server: &MockServer, uncompressed_size: usize) -> ChunkDownloadData {
    ChunkDownloadData {
        url: server.uri(),
        row_count: 1,
        uncompressed_size: uncompressed_size as i64,
        compressed_size: 0,
        headers: HashMap::new(),
    }
}

fn http_client() -> Client {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    Client::new()
}

struct AllocationLimit;

impl AllocationLimit {
    fn set(bytes: usize) -> Self {
        LIMIT.store(bytes, Ordering::SeqCst);
        Self
    }
}

impl Drop for AllocationLimit {
    fn drop(&mut self) {
        LIMIT.store(usize::MAX, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_chunk_that_fits_only_without_doubling_downloads_in_full() {
    let _serial = SERIAL.lock().await;
    let body = vec![7u8; 36 * MB];
    let server = serve_gzip(gzip(&body)).await;
    let chunk = chunk_of(&server, body.len());

    let downloaded = {
        let _limit = AllocationLimit::set(SINGLE_ALLOCATION_LIMIT);
        get_chunk_data(http_client(), chunk, None).await
    };

    assert_eq!(downloaded.unwrap(), body);
}

#[tokio::test]
async fn a_chunk_larger_than_any_allocation_is_reported_instead_of_aborting() {
    let _serial = SERIAL.lock().await;
    let body = vec![7u8; 60 * MB];
    let server = serve_gzip(gzip(&body)).await;
    let chunk = chunk_of(&server, body.len());

    let downloaded = {
        let _limit = AllocationLimit::set(SINGLE_ALLOCATION_LIMIT);
        get_chunk_data(http_client(), chunk, None).await
    };

    assert!(
        matches!(downloaded, Err(ChunkError::ChunkAllocation { .. })),
        "unexpected result: {:?}",
        downloaded.map(|bytes| bytes.len())
    );
}

#[tokio::test]
async fn an_inline_chunk_whose_decoded_size_cannot_be_allocated_is_reported_instead_of_aborting() {
    let _serial = SERIAL.lock().await;
    let encoded = "A".repeat(60 * MB);

    let reader = {
        let _limit = AllocationLimit::set(SINGLE_ALLOCATION_LIMIT);
        single_chunk_reader(encoded, None).await
    };

    assert!(
        matches!(reader, Err(ChunkError::ChunkAllocation { .. })),
        "unexpected result: {}",
        reader.is_ok()
    );
}
