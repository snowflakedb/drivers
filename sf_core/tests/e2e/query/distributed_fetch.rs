use crate::common::snowflake_test_client::{SnowflakeTestClient, unwrap_single_rs_handle};
use arrow::ffi_stream::{ArrowArrayStreamReader, FFI_ArrowArrayStream};
use arrow::record_batch::RecordBatchReader;
use sf_core::protobuf::generated::database_driver_v1::*;

fn read_batches_from_response(
    response: DatabaseFetchChunkResponse,
) -> Vec<arrow::record_batch::RecordBatch> {
    let stream_ptr: *mut FFI_ArrowArrayStream = response.stream.unwrap().into();
    let stream = unsafe { FFI_ArrowArrayStream::from_raw(stream_ptr) };
    let reader = ArrowArrayStreamReader::try_new(stream).unwrap();
    reader.collect::<Result<Vec<_>, _>>().unwrap()
}

#[test]
fn should_return_inline_chunk_for_simple_distributed_fetch_query() {
    // Given Snowflake client is logged in
    let client = SnowflakeTestClient::connect_with_default_auth();

    // When Query "SELECT 42 AS answer, 'hello' AS greeting" is executed
    let stmt = client.new_statement();
    client.set_sql_query(&stmt, "SELECT 42 AS answer, 'hello' AS greeting");
    let execute_result = client.execute_statement_query(&stmt);
    let rs_handle = unwrap_single_rs_handle(&execute_result);

    // Then result chunks should contain at least one inline chunk
    let chunks_result = client.result_set_get_chunks(&rs_handle);
    assert!(
        !chunks_result.chunks.is_empty(),
        "Should have at least one chunk"
    );
    let first_chunk = &chunks_result.chunks[0];
    assert_eq!(first_chunk.format, ChunkFormat::ArrowIpc as i32);
    assert!(
        matches!(&first_chunk.data, Some(result_chunk::Data::Inline(_))),
        "First chunk should be inline"
    );

    // And fetching the inline chunk should return 1 row with 2 columns
    let response = client.fetch_chunk(first_chunk.clone());
    let batches = read_batches_from_response(response);
    assert!(!batches.is_empty());
    let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
    assert_eq!(total_rows, 1);
    assert_eq!(batches[0].num_columns(), 2);
}

#[test]
fn should_return_schema_only_inline_chunk_for_empty_distributed_fetch_result() {
    // Given Snowflake client is logged in
    let client = SnowflakeTestClient::connect_with_default_auth();

    // When Query "SELECT 42 AS answer, 'hello' AS greeting WHERE 1=0" is executed
    let stmt = client.new_statement();
    client.set_sql_query(&stmt, "SELECT 42 AS answer, 'hello' AS greeting WHERE 1=0");
    let execute_result = client.execute_statement_query(&stmt);
    let rs_handle = unwrap_single_rs_handle(&execute_result);

    // Then result chunks should contain exactly one inline chunk with 0 rows
    let chunks_result = client.result_set_get_chunks(&rs_handle);
    assert_eq!(chunks_result.chunks.len(), 1);
    let chunk = &chunks_result.chunks[0];
    assert!(
        matches!(&chunk.data, Some(result_chunk::Data::Inline(_))),
        "The chunk should be inline"
    );
    assert_eq!(chunk.row_count, Some(0));

    // And fetching the inline chunk should return 0 rows with 2 columns
    let response = client.fetch_chunk(chunk.clone());
    let stream_ptr: *mut FFI_ArrowArrayStream = response.stream.unwrap().into();
    // SAFETY: `stream_ptr` comes from this fetch_chunk response and is taken exactly once.
    let stream = unsafe { FFI_ArrowArrayStream::from_raw(stream_ptr) };
    let reader = ArrowArrayStreamReader::try_new(stream).unwrap();
    assert_eq!(reader.schema().fields().len(), 2);
    let total_rows: usize = reader.map(|b| b.unwrap().num_rows()).sum();
    assert_eq!(total_rows, 0);
}

#[test]
fn should_produce_multiple_chunks_for_large_distributed_fetch_result() {
    // Given Snowflake client is logged in
    let client = SnowflakeTestClient::connect_with_default_auth();

    // When Large query generating 500000 rows is executed
    let stmt = client.new_statement();
    client.set_sql_query(
        &stmt,
        "SELECT seq8() AS id, RANDSTR(100, RANDOM()) AS payload \
         FROM TABLE(GENERATOR(ROWCOUNT => 500000)) v ORDER BY id",
    );
    let execute_result = client.execute_statement_query(&stmt);
    let rs_handle = unwrap_single_rs_handle(&execute_result);

    // Then result chunks should contain at least 2 chunks
    let chunks_result = client.result_set_get_chunks(&rs_handle);
    assert!(
        chunks_result.chunks.len() >= 2,
        "Large result should produce at least 2 chunks, got {}",
        chunks_result.chunks.len()
    );

    // And result chunks should contain at least one remote chunk
    let has_remote = chunks_result
        .chunks
        .iter()
        .any(|c| matches!(&c.data, Some(result_chunk::Data::Remote(_))));
    assert!(
        has_remote,
        "Large result should contain at least one remote chunk"
    );

    // And fetching all chunks in one request should return 500000 total rows
    let response = client.fetch_chunks(chunks_result.chunks.clone());
    let batches = read_batches_from_response(response);
    let total_rows: usize = batches.iter().map(|batch| batch.num_rows()).sum();
    assert_eq!(total_rows, 500000);
}
