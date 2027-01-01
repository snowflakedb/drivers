use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opentelemetry::trace::Status;
use opentelemetry::{Context, KeyValue};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{Span, SpanData, SpanProcessor};
use serde_json::{Map, Value, json};

use super::TELEMETRY_ID_FIELD;
use super::names;
use super::serialization::otel_value_to_json;
use super::snowflake_exporter::extract_telemetry_id;

/// Span attributes a forwarded span keeps. Any other attribute, such as a field
/// an `#[instrument]` span records, is dropped.
const SPAN_ATTRIBUTES: &[&str] = &[
    TELEMETRY_ID_FIELD,
    "db.system",
    "event_kind",
    names::SERVICE_NAME,
    names::SERVICE_VERSION,
    names::PROCESS_RUNTIME_NAME,
    names::PROCESS_RUNTIME_VERSION,
    names::PROCESS_RUNTIME_COMPILER,
];

/// The events a forwarded span keeps, each with the attributes it keeps. These
/// are the events the `record_*` helpers in [`super`] add. A `tracing` event
/// recorded on the span is dropped, except one that has an `error` field and no
/// message: tracing-opentelemetry renames it to `exception`, so it is kept
/// without any of its attributes.
const EVENTS: &[(&str, &[&str])] = &[
    (
        names::EVENT_SESSION_INIT,
        &[
            names::SERVICE_NAME,
            names::SERVICE_VERSION,
            names::PROCESS_RUNTIME_NAME,
            names::PROCESS_RUNTIME_VERSION,
            names::PROCESS_RUNTIME_COMPILER,
            names::OS_TYPE,
            names::OS_VERSION,
            names::HOST_ARCH,
        ],
    ),
    (
        names::EVENT_API_CALL,
        &[names::API_METHOD, names::API_ARGUMENTS],
    ),
    (
        names::EVENT_EXCEPTION,
        &[names::EXCEPTION_TYPE, names::EXCEPTION_SOURCE],
    ),
    (names::EVENT_STAGE_BINDING_DISABLED, &[]),
];

/// Receives one ended span as a UTF-8 JSON document. The buffer is freed as soon
/// as the callback returns, so the callee copies whatever it keeps. The callback
/// runs on the thread that ended the span and must not unwind.
pub type CSpanCallback = unsafe extern "C" fn(payload: *const u8, len: usize);

/// Hands the wrapper the operation spans of Snowflake connections, the ones that
/// carry [`TELEMETRY_ID_FIELD`], reduced to [`SPAN_ATTRIBUTES`] and [`EVENTS`].
/// Every other `sf_core` span, and every other attribute and event, stays in the
/// core. The status keeps its code only: tracing-opentelemetry sets an error
/// description from the text of an `error` field.
///
/// Every forwarded span is the root of its trace: the payload carries the trace
/// id but no parent span id. An operation span's parent is usually an
/// `#[instrument]` span of the protobuf layer, which carries no telemetry id and
/// is not forwarded, and the payload omits the span's own id, so a forwarded
/// parent id would match no span the wrapper receives. A nested operation span
/// keeps the trace id of the span it is nested in.
#[derive(Debug)]
pub struct ForeignSpanProcessor {
    callback: CSpanCallback,
}

impl ForeignSpanProcessor {
    pub fn new(callback: CSpanCallback) -> Self {
        Self { callback }
    }
}

impl SpanProcessor for ForeignSpanProcessor {
    fn on_start(&self, _span: &mut Span, _cx: &Context) {}

    fn on_end(&self, span: SpanData) {
        if !span.span_context.is_sampled() || extract_telemetry_id(&span.attributes).is_none() {
            return;
        }
        let payload = span_to_json(&span).to_string();
        // SAFETY: `payload` stays alive for the whole call, and the callback
        // contract forbids retaining the pointer after it returns.
        unsafe { (self.callback)(payload.as_ptr(), payload.len()) };
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }

    fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
        Ok(())
    }
}

pub(crate) fn span_to_json(span: &SpanData) -> Value {
    let status = match &span.status {
        Status::Unset => "unset",
        Status::Ok => "ok",
        Status::Error { .. } => "error",
    };
    let events: Vec<Value> = span
        .events
        .iter()
        .filter_map(|event| {
            let (_, keep) = EVENTS.iter().find(|(name, _)| *name == event.name)?;
            Some(json!({
                "name": event.name,
                "time_unix_nanos": unix_nanos(event.timestamp),
                "attributes": attributes_to_json(&event.attributes, keep),
            }))
        })
        .collect();

    json!({
        "name": span.name,
        "trace_id": span.span_context.trace_id().to_string(),
        "start_unix_nanos": unix_nanos(span.start_time),
        "end_unix_nanos": unix_nanos(span.end_time),
        "status": status,
        "attributes": attributes_to_json(&span.attributes, SPAN_ATTRIBUTES),
        "events": events,
    })
}

fn attributes_to_json(attributes: &[KeyValue], keep: &[&str]) -> Value {
    let map: Map<String, Value> = attributes
        .iter()
        .filter(|kv| keep.contains(&kv.key.as_str()))
        .map(|kv| (kv.key.as_str().to_string(), otel_value_to_json(&kv.value)))
        .collect();
    Value::Object(map)
}

fn unix_nanos(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Defines a [`CSpanCallback`] named `$callback` that appends each payload to the
/// static `$store`. A C callback carries no user data, so each test that inspects
/// payloads needs its own pair.
#[cfg(test)]
macro_rules! capturing_span_callback {
    ($callback:ident, $store:ident) => {
        static $store: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

        unsafe extern "C" fn $callback(payload: *const u8, len: usize) {
            // SAFETY: the processor passes a live buffer of `len` bytes for the call.
            let bytes = unsafe { std::slice::from_raw_parts(payload, len) };
            $store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(String::from_utf8_lossy(bytes).into_owned());
        }
    };
}

#[cfg(test)]
pub(crate) use capturing_span_callback;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apis::database_driver_v1::connection::WrapperIdentity;
    use crate::telemetry::environment::EnvironmentInfo;
    use opentelemetry::InstrumentationScope;
    use opentelemetry::trace::{
        Event, SpanContext, SpanId, SpanKind, TraceFlags, TraceId, TraceState, TracerProvider as _,
    };
    use tracing_subscriber::layer::SubscriberExt;

    fn event(name: &str, millis: u64, attributes: Vec<KeyValue>) -> Event {
        Event::new(
            name.to_string(),
            UNIX_EPOCH + Duration::from_millis(millis),
            attributes,
            0,
        )
    }

    fn test_span(status: Status, flags: TraceFlags, attributes: Vec<KeyValue>) -> SpanData {
        SpanData {
            span_context: SpanContext::new(
                TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").unwrap(),
                SpanId::from_hex("0102030405060708").unwrap(),
                flags,
                false,
                TraceState::default(),
            ),
            parent_span_id: SpanId::from_hex("1112131415161718").unwrap(),
            parent_span_is_remote: false,
            span_kind: SpanKind::Internal,
            name: "statement_execute_query".into(),
            start_time: UNIX_EPOCH + Duration::from_millis(1_700_000_000_000),
            end_time: UNIX_EPOCH + Duration::from_millis(1_700_000_001_500),
            attributes,
            dropped_attributes_count: 0,
            events: Default::default(),
            links: Default::default(),
            status,
            instrumentation_scope: InstrumentationScope::builder("test").build(),
        }
    }

    fn op_span_attributes() -> Vec<KeyValue> {
        vec![
            KeyValue::new("db.system", "snowflake"),
            KeyValue::new(TELEMETRY_ID_FIELD, "7"),
            KeyValue::new("event_kind", "span"),
        ]
    }

    fn span_with_unlisted_fields() -> SpanData {
        let mut attributes = op_span_attributes();
        attributes.push(KeyValue::new("login_name", "jsmith"));
        let mut span = test_span(
            Status::error("SnowflakeDbException"),
            TraceFlags::SAMPLED,
            attributes,
        );
        span.events.events.push(event(
            "exception",
            1_700_000_001_000,
            vec![
                KeyValue::new("exception.type", "DriverException"),
                KeyValue::new("exception.source", "server"),
                KeyValue::new("exception.message", "SELECT 'secret'"),
            ],
        ));
        span.events.events.push(event(
            "api_call",
            1_700_000_001_100,
            vec![
                KeyValue::new("api_method", "execute"),
                KeyValue::new("api_arguments", "sql,params"),
            ],
        ));
        span.events.events.push(event(
            "logging in",
            1_700_000_001_200,
            vec![KeyValue::new(
                "login_url",
                "https://acct.snowflakecomputing.com",
            )],
        ));
        span
    }

    #[test]
    fn span_to_json_keeps_only_allowlisted_attributes_and_events() {
        let json = span_to_json(&span_with_unlisted_fields());

        assert_eq!(
            json,
            json!({
                "name": "statement_execute_query",
                "trace_id": "0102030405060708090a0b0c0d0e0f10",
                "start_unix_nanos": 1_700_000_000_000_000_000_u64,
                "end_unix_nanos": 1_700_000_001_500_000_000_u64,
                "status": "error",
                "attributes": {
                    "db.system": "snowflake",
                    TELEMETRY_ID_FIELD: "7",
                    "event_kind": "span",
                },
                "events": [
                    {
                        "name": "exception",
                        "time_unix_nanos": 1_700_000_001_000_000_000_u64,
                        "attributes": {
                            "exception.type": "DriverException",
                            "exception.source": "server",
                        },
                    },
                    {
                        "name": "api_call",
                        "time_unix_nanos": 1_700_000_001_100_000_000_u64,
                        "attributes": {
                            "api_method": "execute",
                            "api_arguments": "sql,params",
                        },
                    },
                ],
            })
        );
    }

    #[test]
    fn span_to_json_omits_the_parent_span_id() {
        let span = test_span(Status::Ok, TraceFlags::SAMPLED, op_span_attributes());

        let json = span_to_json(&span);

        assert_eq!(json.get("parent_span_id"), None);
        assert_eq!(json["status"], "ok");
    }

    capturing_span_callback!(capture_nested, NESTED);

    #[test]
    fn op_spans_nested_under_unforwarded_spans_reach_the_callback_as_roots_of_one_trace() {
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_span_processor(ForeignSpanProcessor::new(capture_nested))
            .build();
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        let subscriber = tracing_subscriber::registry().with(
            tracing_opentelemetry::OpenTelemetryLayer::new(provider.tracer("test")),
        );

        tracing::subscriber::with_default(subscriber, || {
            let rpc = tracing::info_span!("DatabaseDriverV1::statement_execute_query");
            let _rpc = rpc.enter();
            let outer = crate::snowflake_op_span!("statement_execute_query", Some(42_u64));
            let _outer = outer.enter();
            let inner_rpc = tracing::info_span!("DatabaseDriverV1::statement_execute_query");
            let _inner_rpc = inner_rpc.enter();
            drop(crate::snowflake_op_span!("statement_execute_query", Some(42_u64)).entered());
        });

        let received = NESTED.lock().unwrap_or_else(|e| e.into_inner());
        let spans: Vec<Value> = received
            .iter()
            .map(|payload| serde_json::from_str(payload).unwrap())
            .collect();
        assert_eq!(spans.len(), 2, "{received:?}");
        assert!(
            spans
                .iter()
                .all(|span| span.get("parent_span_id").is_none()),
            "{received:?}"
        );
        assert_eq!(spans[0]["trace_id"], spans[1]["trace_id"]);
    }

    capturing_span_callback!(capture_direct, DIRECT);

    #[test]
    fn on_end_forwards_only_sampled_spans_of_a_connection() {
        let processor = ForeignSpanProcessor::new(capture_direct);
        let without_id = vec![KeyValue::new("db.system", "snowflake")];

        processor.on_end(test_span(Status::Ok, TraceFlags::SAMPLED, without_id));
        processor.on_end(test_span(
            Status::Ok,
            TraceFlags::default(),
            op_span_attributes(),
        ));
        processor.on_end(test_span(
            Status::Ok,
            TraceFlags::SAMPLED,
            op_span_attributes(),
        ));

        let received = DIRECT.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), 1, "{received:?}");
        let span: Value = serde_json::from_str(&received[0]).unwrap();
        assert_eq!(span["attributes"][TELEMETRY_ID_FIELD], "7");
    }

    capturing_span_callback!(capture, RECEIVED);

    #[test]
    fn only_the_op_span_reaches_the_callback_without_its_tracing_events() {
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_span_processor(ForeignSpanProcessor::new(capture))
            .build();
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        let subscriber = tracing_subscriber::registry().with(
            tracing_opentelemetry::OpenTelemetryLayer::new(provider.tracer("test")),
        );

        tracing::subscriber::with_default(subscriber, || {
            let op_span = crate::snowflake_op_span!("connection_init", Some(42_u64));
            let _entered = op_span.enter();
            tracing::info!(
                login_url = "https://acct.snowflakecomputing.com",
                "logging in"
            );
            let child = tracing::info_span!("login", login_name = "jsmith");
            drop(child.enter());
        });

        let received = RECEIVED.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), 1, "{received:?}");
        let span: Value = serde_json::from_str(&received[0]).unwrap();
        assert_eq!(span["name"], "connection_init");
        assert_eq!(span["attributes"][TELEMETRY_ID_FIELD], "42");
        assert_eq!(span["attributes"]["event_kind"], "span");
        assert_eq!(span["events"], json!([]));
    }

    capturing_span_callback!(capture_error_event, ERROR_EVENT);

    #[test]
    fn error_text_of_a_tracing_error_event_does_not_reach_the_callback() {
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_span_processor(ForeignSpanProcessor::new(capture_error_event))
            .build();
        let subscriber = tracing_subscriber::registry().with(
            tracing_opentelemetry::OpenTelemetryLayer::new(provider.tracer("test")),
        );
        let error = "login failed for jsmith";

        tracing::subscriber::with_default(subscriber, || {
            let op_span = crate::snowflake_op_span!("connection_close", Some(42_u64));
            let _entered = op_span.enter();
            tracing::warn!(error = %error, "Failed to re-derive LogoutConfig");
            tracing::warn!(error = %error);
        });

        let received = ERROR_EVENT.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), 1, "{received:?}");
        assert!(!received[0].contains("jsmith"), "{}", received[0]);
        let span: Value = serde_json::from_str(&received[0]).unwrap();
        assert_eq!(span["status"], "error");
        assert_eq!(span.get("status_description"), None);
        let events: Vec<(&Value, &Value)> = span["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (&e["name"], &e["attributes"]))
            .collect();
        assert_eq!(events, [(&json!("exception"), &json!({}))]);
    }

    capturing_span_callback!(capture_recorded, RECORDED);

    fn environment_info() -> EnvironmentInfo {
        EnvironmentInfo {
            os_name: "os".into(),
            os_version: "6.7".into(),
            os_architecture: "arch".into(),
            driver_name: "driver".into(),
            driver_version: "1.2.3".into(),
            language_runtime: "runtime".into(),
            language_version: "4.5".into(),
            language_compiler: Some("compiler".into()),
        }
    }

    #[test]
    fn events_added_by_the_record_helpers_survive_the_allowlist() {
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_span_processor(ForeignSpanProcessor::new(capture_recorded))
            .build();
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        let subscriber = tracing_subscriber::registry().with(
            tracing_opentelemetry::OpenTelemetryLayer::new(provider.tracer("test")),
        );

        tracing::subscriber::with_default(subscriber, || {
            let op_span = crate::snowflake_op_span!("statement_execute_query", Some(42_u64));
            let _entered = op_span.enter();
            super::super::record_session_init(&environment_info());
            super::super::record_api_call("execute", &["sql".to_string(), "params".to_string()]);
            super::super::record_exception("DriverException", "server");
            super::super::record_stage_binding_disabled();
        });

        let received = RECORDED.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), 1, "{received:?}");
        let span: Value = serde_json::from_str(&received[0]).unwrap();
        let events: Vec<(&Value, &Value)> = span["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (&e["name"], &e["attributes"]))
            .collect();
        assert_eq!(
            events,
            [
                (
                    &json!("session_init"),
                    &json!({
                        "service.name": "driver",
                        "service.version": "1.2.3",
                        "process.runtime.name": "runtime",
                        "process.runtime.version": "4.5",
                        "process.runtime.compiler": "compiler",
                        "os.type": "os",
                        "os.version": "6.7",
                        "host.arch": "arch",
                    })
                ),
                (
                    &json!("api_call"),
                    &json!({ "api_method": "execute", "api_arguments": "sql,params" })
                ),
                (
                    &json!("exception"),
                    &json!({ "exception.type": "DriverException", "exception.source": "server" })
                ),
                (&json!("stage_binding_disabled"), &json!({})),
            ]
        );
    }

    #[test]
    fn wrapper_identity_attributes_are_all_allowlisted() {
        let identity = WrapperIdentity {
            driver_name: "driver".into(),
            driver_version: "1.2.3".into(),
            language_runtime: "runtime".into(),
            language_version: "4.5".into(),
            language_compiler: Some("compiler".into()),
            ..Default::default()
        };

        let emitted = super::super::wrapper_identity_attributes(&identity);

        let dropped: Vec<&str> = emitted
            .iter()
            .map(|kv| kv.key.as_str())
            .filter(|key| !SPAN_ATTRIBUTES.contains(key))
            .collect();
        assert_eq!(dropped, Vec::<&str>::new());
    }

    #[test]
    fn unix_nanos_maps_a_time_before_the_epoch_to_zero() {
        assert_eq!(unix_nanos(UNIX_EPOCH - Duration::from_secs(1)), 0);
        assert_eq!(
            unix_nanos(UNIX_EPOCH + Duration::from_secs(1)),
            1_000_000_000
        );
    }

    #[test]
    fn unix_nanos_saturates_for_a_time_beyond_the_u64_nanosecond_range() {
        let far_future = UNIX_EPOCH
            .checked_add(Duration::from_secs(600 * 365 * 24 * 3600))
            .expect("representable");
        assert_eq!(unix_nanos(far_future), u64::MAX);
    }

    capturing_span_callback!(capture_threaded, THREADED);

    #[test]
    fn on_end_delivers_each_span_exactly_once_across_threads() {
        const THREADS: usize = 8;
        const SPANS_PER_THREAD: usize = 25;
        let processor = ForeignSpanProcessor::new(capture_threaded);

        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    for _ in 0..SPANS_PER_THREAD {
                        processor.on_end(test_span(
                            Status::Ok,
                            TraceFlags::SAMPLED,
                            op_span_attributes(),
                        ));
                    }
                });
            }
        });

        let received = THREADED.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(received.len(), THREADS * SPANS_PER_THREAD);
        assert!(
            received
                .iter()
                .all(|payload| serde_json::from_str::<Value>(payload).is_ok())
        );
    }
}
