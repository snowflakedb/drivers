use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{InstrumentationScope, KeyValue};
use opentelemetry_sdk::trace::SpanData;
use sf_core::telemetry::serialization::spans_to_snowflake_payload;
use std::time::{Duration, UNIX_EPOCH};

fn make_span(name: &'static str, attributes: Vec<KeyValue>) -> SpanData {
    SpanData {
        span_context: SpanContext::new(
            TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").unwrap(),
            SpanId::from_hex("0102030405060708").unwrap(),
            TraceFlags::default(),
            false,
            TraceState::default(),
        ),
        parent_span_id: SpanId::INVALID,
        parent_span_is_remote: false,
        span_kind: SpanKind::Internal,
        name: name.into(),
        start_time: UNIX_EPOCH + Duration::from_millis(1700000000000),
        end_time: UNIX_EPOCH + Duration::from_millis(1700000001000),
        attributes,
        dropped_attributes_count: 0,
        events: Default::default(),
        links: Default::default(),
        status: Status::Ok,
        instrumentation_scope: InstrumentationScope::builder("test").build(),
    }
}

#[test]
fn session_init_span_produces_correct_snowflake_json() {
    let span = make_span(
        "session_init",
        vec![
            KeyValue::new("service.name", "snowflake-python"),
            KeyValue::new("service.version", "3.5.0"),
            KeyValue::new("os.type", "linux"),
            KeyValue::new("os.version", "6.1"),
            KeyValue::new("host.arch", "aarch64"),
            KeyValue::new("process.runtime.name", "CPython"),
            KeyValue::new("process.runtime.version", "3.11.6"),
            KeyValue::new("snowflake.driver.core_version", "0.1.0"),
            KeyValue::new("snowflake.driver.is_ci_cd", false),
            KeyValue::new("snowflake.driver.is_interactive", true),
        ],
    );

    let payload = spans_to_snowflake_payload(&[span]);

    let logs = payload["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 1);

    let msg = &logs[0]["message"];
    assert_eq!(msg["type"], "session_init");
    assert_eq!(msg["service.name"], "snowflake-python");
    assert_eq!(msg["service.version"], "3.5.0");
    assert_eq!(msg["os.type"], "linux");
    assert_eq!(msg["host.arch"], "aarch64");
    assert_eq!(msg["process.runtime.name"], "CPython");
    assert_eq!(msg["snowflake.driver.core_version"], "0.1.0");
    assert_eq!(msg["snowflake.driver.is_ci_cd"], false);
    assert_eq!(msg["snowflake.driver.is_interactive"], true);

    assert_eq!(logs[0]["timestamp"], "1700000000000");
}

#[test]
fn multiple_spans_produce_multiple_log_entries() {
    let spans = vec![
        make_span(
            "session_init",
            vec![KeyValue::new("service.name", "python")],
        ),
        make_span(
            "driver_exception",
            vec![KeyValue::new("exception.type", "RuntimeError")],
        ),
    ];

    let payload = spans_to_snowflake_payload(&spans);
    let logs = payload["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0]["message"]["type"], "session_init");
    assert_eq!(logs[1]["message"]["type"], "driver_exception");
}

#[test]
fn span_events_produce_separate_log_entries() {
    use opentelemetry::trace::Event;

    let mut span = make_span(
        "connection",
        vec![KeyValue::new("snowflake.session.id", 42i64)],
    );
    let event = Event::new(
        "exception",
        UNIX_EPOCH + Duration::from_millis(1700000000500),
        vec![
            KeyValue::new("exception.type", "ConnectionError"),
            KeyValue::new("exception.message", "timeout after 30s"),
        ],
        0,
    );
    let mut events = opentelemetry_sdk::trace::SpanEvents::default();
    events.events.push(event);
    span.events = events;

    let payload = spans_to_snowflake_payload(&[span]);
    let logs = payload["logs"].as_array().unwrap();

    // Event becomes its own log entry, inheriting span attributes.
    assert_eq!(logs.len(), 1);
    let msg = &logs[0]["message"];
    assert_eq!(msg["type"], "exception");
    assert_eq!(msg["exception.type"], "ConnectionError");
    assert_eq!(msg["exception.message"], "timeout after 30s");
    assert_eq!(msg["snowflake.session.id"], 42);
    assert_eq!(logs[0]["timestamp"], "1700000000500");
}

#[test]
fn span_with_multiple_events_produces_multiple_entries() {
    use opentelemetry::trace::Event;

    let mut span = make_span(
        "connection",
        vec![KeyValue::new("snowflake.session.id", 1i64)],
    );
    let mut events = opentelemetry_sdk::trace::SpanEvents::default();
    events.events.push(Event::new(
        "session_init",
        UNIX_EPOCH + Duration::from_millis(1700000000000),
        vec![KeyValue::new("service.name", "python")],
        0,
    ));
    events.events.push(Event::new(
        "api_call",
        UNIX_EPOCH + Duration::from_millis(1700000000100),
        vec![KeyValue::new("api_method", "cursor.execute")],
        0,
    ));
    span.events = events;

    let payload = spans_to_snowflake_payload(&[span]);
    let logs = payload["logs"].as_array().unwrap();

    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0]["message"]["type"], "session_init");
    assert_eq!(logs[0]["message"]["service.name"], "python");
    assert_eq!(logs[0]["message"]["snowflake.session.id"], 1);
    assert_eq!(logs[1]["message"]["type"], "api_call");
    assert_eq!(logs[1]["message"]["api_method"], "cursor.execute");
    assert_eq!(logs[1]["message"]["snowflake.session.id"], 1);
}

#[test]
fn api_call_event_inherits_wrapper_identity_from_span() {
    use opentelemetry::trace::Event;

    let mut span = make_span(
        "wrapper_api_usage",
        vec![
            KeyValue::new("snowflake.session.id", 99i64),
            KeyValue::new("service.name", "snowflake-connector-python"),
            KeyValue::new("service.version", "3.5.0"),
            KeyValue::new("process.runtime.name", "CPython"),
            KeyValue::new("process.runtime.version", "3.12.1"),
            KeyValue::new("process.runtime.compiler", "GCC 13.2.0"),
        ],
    );
    let mut events = opentelemetry_sdk::trace::SpanEvents::default();
    events.events.push(Event::new(
        "api_call",
        UNIX_EPOCH + Duration::from_millis(1700000000100),
        vec![KeyValue::new("api_method", "SnowflakeCursor.execute")],
        0,
    ));
    span.events = events;

    let payload = spans_to_snowflake_payload(&[span]);
    let logs = payload["logs"].as_array().unwrap();

    assert_eq!(logs.len(), 1);
    let msg = &logs[0]["message"];
    assert_eq!(msg["type"], "api_call");
    assert_eq!(msg["api_method"], "SnowflakeCursor.execute");
    assert_eq!(msg["snowflake.session.id"], 99);
    assert_eq!(msg["service.name"], "snowflake-connector-python");
    assert_eq!(msg["service.version"], "3.5.0");
    assert_eq!(msg["process.runtime.name"], "CPython");
    assert_eq!(msg["process.runtime.version"], "3.12.1");
    assert_eq!(msg["process.runtime.compiler"], "GCC 13.2.0");
}

#[test]
fn exception_event_inherits_wrapper_identity_from_span() {
    use opentelemetry::trace::Event;

    let mut span = make_span(
        "wrapper_error",
        vec![
            KeyValue::new("snowflake.session.id", 42i64),
            KeyValue::new("service.name", "snowflake-connector-python"),
            KeyValue::new("service.version", "3.5.0"),
            KeyValue::new("process.runtime.name", "CPython"),
            KeyValue::new("process.runtime.version", "3.12.1"),
        ],
    );
    let mut events = opentelemetry_sdk::trace::SpanEvents::default();
    events.events.push(Event::new(
        "exception",
        UNIX_EPOCH + Duration::from_millis(1700000000200),
        vec![
            KeyValue::new("exception.type", "ProgrammingError"),
            KeyValue::new("exception.source", "wrapper"),
        ],
        0,
    ));
    span.events = events;

    let payload = spans_to_snowflake_payload(&[span]);
    let logs = payload["logs"].as_array().unwrap();

    assert_eq!(logs.len(), 1);
    let msg = &logs[0]["message"];
    assert_eq!(msg["type"], "exception");
    assert_eq!(msg["exception.type"], "ProgrammingError");
    assert_eq!(msg["exception.source"], "wrapper");
    assert_eq!(msg["snowflake.session.id"], 42);
    assert_eq!(msg["service.name"], "snowflake-connector-python");
    assert_eq!(msg["service.version"], "3.5.0");
    assert_eq!(msg["process.runtime.name"], "CPython");
    assert_eq!(msg["process.runtime.version"], "3.12.1");
}

#[test]
fn api_call_event_serializes_passed_arguments() {
    use opentelemetry::trace::Event;

    let mut span = make_span(
        "wrapper_api_usage",
        vec![KeyValue::new("snowflake.session.id", 7i64)],
    );
    let mut events = opentelemetry_sdk::trace::SpanEvents::default();
    // Mirrors what `telemetry::record_api_call` attaches: a comma-joined list
    // of argument names (names only — never values).
    events.events.push(Event::new(
        "api_call",
        UNIX_EPOCH + Duration::from_millis(1700000000100),
        vec![
            KeyValue::new("api_method", "SnowflakeCursor.execute"),
            KeyValue::new("api_arguments", "command,params"),
        ],
        0,
    ));
    span.events = events;

    let payload = spans_to_snowflake_payload(&[span]);
    let logs = payload["logs"].as_array().unwrap();

    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["message"]["type"], "api_call");
    assert_eq!(logs[0]["message"]["api_method"], "SnowflakeCursor.execute");
    assert_eq!(logs[0]["message"]["api_arguments"], "command,params");
}
