use std::time::Duration;

use super::common::{
    SESSION_ID, TELEMETRY_ID, decompress_gzip_json, make_active_session, make_registry,
};
use opentelemetry::KeyValue;
use opentelemetry::trace::Status;
use serde_json::json;
use sf_core::telemetry::flush_config::TelemetryFlushConfig;
use sf_core::telemetry::session_telemetry::SessionTelemetry;
use sf_core::telemetry::wrapper_span::{WrapperSpan, WrapperSpanEvent};
use sf_core::telemetry::{SESSION_ID_FIELD, TELEMETRY_ID_FIELD};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const INTERVAL: Duration = Duration::from_millis(50);

fn flush_config(size: usize) -> TelemetryFlushConfig {
    TelemetryFlushConfig {
        size,
        interval: INTERVAL,
    }
}

fn wrapper_span(name: &str, events: Vec<WrapperSpanEvent>) -> WrapperSpan {
    WrapperSpan {
        name: name.to_string(),
        scope: "".to_string(),
        start_unix_nanos: 1_700_000_000_000_000_000,
        end_unix_nanos: 1_700_000_000_250_000_000,
        status: Status::Ok,
        attributes: vec![KeyValue::new("db.system", "snowflake")],
        events,
    }
}

async fn mount_telemetry_endpoint(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/telemetry/send"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"success": true})))
        .mount(server)
        .await;
}

/// Polls for up to five seconds, far longer than [`INTERVAL`], so a loaded runner
/// does not fail a flush that is merely late.
async fn wait_for_requests(server: &MockServer, count: usize) -> Vec<wiremock::Request> {
    for _ in 0..500 {
        let requests = server.received_requests().await.unwrap();
        if requests.len() >= count {
            return requests;
        }
        tokio::time::sleep(INTERVAL / 5).await;
    }
    panic!(
        "expected at least {count} telemetry request(s), got {}",
        server.received_requests().await.unwrap().len()
    );
}

async fn assert_request_count_stays(server: &MockServer, count: usize, message: &str) {
    tokio::time::sleep(INTERVAL * 4).await;
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        count,
        "{message}"
    );
}

#[tokio::test]
async fn should_send_buffered_wrapper_span_without_waiting_for_close() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(TELEMETRY_ID, flush_config(100));

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("ExecuteNonQuery", vec![]).into_span_data(None),
    );

    let requests = wait_for_requests(&server, 1).await;
    assert_eq!(requests.len(), 1);
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(
        body,
        json!({
            "logs": [{
                "message": {
                    "type": "ExecuteNonQuery",
                    "db.system": "snowflake",
                    "event_kind": "span",
                    SESSION_ID_FIELD: SESSION_ID,
                    "duration_ms": 250,
                },
                "timestamp": "1700000000000",
            }]
        })
    );
    assert!(body["logs"][0]["message"].get(TELEMETRY_ID_FIELD).is_none());
}

#[tokio::test]
async fn should_send_the_wrapper_span_and_one_entry_per_event() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span(
            "ExecuteNonQuery",
            vec![
                WrapperSpanEvent {
                    name: "RowCountOverflow".to_string(),
                    time_unix_nanos: 1_700_000_000_100_000_000,
                    attributes: vec![],
                },
                WrapperSpanEvent {
                    name: "exception".to_string(),
                    time_unix_nanos: 1_700_000_000_200_000_000,
                    attributes: vec![KeyValue::new("exception.type", "SnowflakeDbException")],
                },
            ],
        )
        .into_span_data(None),
    );
    telemetry.flush_connection(TELEMETRY_ID).await;

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(
        body["logs"],
        json!([
            {
                "message": {
                    "type": "ExecuteNonQuery",
                    "db.system": "snowflake",
                    "event_kind": "span",
                    SESSION_ID_FIELD: SESSION_ID,
                    "duration_ms": 250,
                },
                "timestamp": "1700000000000",
            },
            {
                "message": {
                    "type": "RowCountOverflow",
                    "db.system": "snowflake",
                    "event_kind": "event",
                    SESSION_ID_FIELD: SESSION_ID,
                },
                "timestamp": "1700000000100",
            },
            {
                "message": {
                    "type": "exception",
                    "db.system": "snowflake",
                    "event_kind": "event",
                    "exception.type": "SnowflakeDbException",
                    SESSION_ID_FIELD: SESSION_ID,
                },
                "timestamp": "1700000000200",
            },
        ])
    );
}

#[tokio::test]
async fn should_not_post_on_tick_when_buffer_is_empty() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(TELEMETRY_ID, flush_config(100));

    assert_request_count_stays(&server, 0, "ticks over an empty buffer send nothing").await;

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("after_idle", vec![]).into_span_data(None),
    );
    wait_for_requests(&server, 1).await;
    assert_request_count_stays(
        &server,
        1,
        "the periodic task is still ticking and sends the span once",
    )
    .await;
}

#[tokio::test]
async fn should_stop_periodic_flush_on_discard_while_the_connection_stays_registered() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(TELEMETRY_ID, flush_config(100));
    telemetry.discard_connection(TELEMETRY_ID);

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("after_discard", vec![]).into_span_data(None),
    );

    assert_request_count_stays(&server, 0, "no periodic task is left to send the span").await;
    telemetry.flush_connection(TELEMETRY_ID).await;
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        1,
        "the span was buffered, not dropped"
    );
}

#[tokio::test]
async fn should_flush_at_the_connections_own_size_instead_of_the_default() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(
        TELEMETRY_ID,
        TelemetryFlushConfig {
            size: 2,
            interval: Duration::from_secs(3600),
        },
    );

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("first", vec![]).into_span_data(None),
    );
    assert_request_count_stays(&server, 0, "one record is below the size of 2").await;
    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("second", vec![]).into_span_data(None),
    );

    let requests = wait_for_requests(&server, 1).await;
    assert_eq!(requests.len(), 1);
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(log_types(&body), ["first", "second"]);
}

fn log_types(body: &serde_json::Value) -> Vec<String> {
    body["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|log| log["message"]["type"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn should_keep_each_connections_size_separate() {
    const OTHER_TELEMETRY_ID: u64 = 8;
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let registry = make_registry(TELEMETRY_ID, make_active_session(&server.uri()));
    registry
        .write()
        .unwrap()
        .insert(OTHER_TELEMETRY_ID, make_active_session(&server.uri()));
    let telemetry = SessionTelemetry::new(registry);
    let hour = Duration::from_secs(3600);
    telemetry.register_connection_for_periodic_flush(
        TELEMETRY_ID,
        TelemetryFlushConfig {
            size: 1,
            interval: hour,
        },
    );
    telemetry.register_connection_for_periodic_flush(
        OTHER_TELEMETRY_ID,
        TelemetryFlushConfig {
            size: 3,
            interval: hour,
        },
    );

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("small", vec![]).into_span_data(None),
    );
    telemetry.add_wrapper_span(
        OTHER_TELEMETRY_ID,
        wrapper_span("large", vec![]).into_span_data(None),
    );

    let requests = wait_for_requests(&server, 1).await;
    assert_request_count_stays(&server, 1, "the size-3 connection has not reached its size").await;
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(log_types(&body), ["small"]);

    telemetry.add_wrapper_span(
        OTHER_TELEMETRY_ID,
        wrapper_span("large", vec![]).into_span_data(None),
    );
    assert_request_count_stays(&server, 1, "two records are below the size of 3").await;
    telemetry.add_wrapper_span(
        OTHER_TELEMETRY_ID,
        wrapper_span("large", vec![]).into_span_data(None),
    );

    let requests = wait_for_requests(&server, 2).await;
    assert_eq!(requests.len(), 2);
    let body = decompress_gzip_json(&requests[1].body);
    assert_eq!(log_types(&body), ["large", "large", "large"]);
}

#[tokio::test]
async fn should_use_the_default_size_again_after_the_connection_is_discarded() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(
        TELEMETRY_ID,
        TelemetryFlushConfig {
            size: 1,
            interval: Duration::from_secs(3600),
        },
    );
    telemetry.discard_connection(TELEMETRY_ID);

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("after_discard", vec![]).into_span_data(None),
    );

    assert_request_count_stays(&server, 0, "a size of 1 would have sent the record at once").await;
    telemetry.flush_connection(TELEMETRY_ID).await;
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "the record was buffered, not dropped");
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(log_types(&body), ["after_discard"]);
}

#[tokio::test]
async fn should_use_the_default_size_again_after_the_connection_flushes_on_close() {
    let server = MockServer::start().await;
    mount_telemetry_endpoint(&server).await;
    let telemetry = SessionTelemetry::new(make_registry(
        TELEMETRY_ID,
        make_active_session(&server.uri()),
    ));
    telemetry.register_connection_for_periodic_flush(
        TELEMETRY_ID,
        TelemetryFlushConfig {
            size: 1,
            interval: Duration::from_secs(3600),
        },
    );
    telemetry.flush_connection(TELEMETRY_ID).await;

    telemetry.add_wrapper_span(
        TELEMETRY_ID,
        wrapper_span("after_close", vec![]).into_span_data(None),
    );

    assert_request_count_stays(&server, 0, "a size of 1 would have sent the record at once").await;
    telemetry.flush_connection(TELEMETRY_ID).await;
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "the record was buffered, not dropped");
    let body = decompress_gzip_json(&requests[0].body);
    assert_eq!(body["logs"][0]["message"]["type"], "after_close");
}
