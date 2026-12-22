use std::borrow::Cow;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opentelemetry::trace::{Event, SpanContext, SpanId, SpanKind, Status};
use opentelemetry::{InstrumentationScope, KeyValue};
use opentelemetry_sdk::trace::{SpanData, SpanEvents, SpanLinks};

use super::{SESSION_ID_FIELD, TELEMETRY_ID_FIELD, wrapper_identity_attributes};
use crate::apis::database_driver_v1::connection::WrapperIdentity;

const WRAPPER_SCOPE: &str = "snowflake.wrapper";
const SCOPE_NAME_FIELD: &str = "otel.scope.name";

/// Keys the core writes on wrapper span and event entries. A wrapper attribute
/// with one of these keys is dropped so it can't replace the core's value.
const RESERVED_KEYS: &[&str] = &[
    "type",
    "event_kind",
    "duration_ms",
    "status",
    "status_description",
    SCOPE_NAME_FIELD,
    SESSION_ID_FIELD,
    TELEMETRY_ID_FIELD,
    "service.name",
    "service.version",
    "process.runtime.name",
    "process.runtime.version",
    "process.runtime.compiler",
];

#[derive(Debug, Clone, PartialEq)]
pub struct WrapperSpanEvent {
    pub name: String,
    pub time_unix_nanos: i64,
    pub attributes: Vec<KeyValue>,
}

/// A span a wrapper recorded on its own side of the FFI boundary. It enters the
/// span lane as [`SpanData`] without passing through the tracer provider, so the
/// foreign span sink never echoes it back to the wrapper.
#[derive(Debug, Clone, PartialEq)]
pub struct WrapperSpan {
    pub name: String,
    /// Name of the wrapper-side source that recorded the span, such as a dotnet
    /// `ActivitySource`. Empty when the wrapper does not send one.
    pub scope: String,
    pub start_unix_nanos: i64,
    pub end_unix_nanos: i64,
    pub status: Status,
    pub attributes: Vec<KeyValue>,
    pub events: Vec<WrapperSpanEvent>,
}

impl WrapperSpan {
    pub fn into_span_data(self, identity: Option<&WrapperIdentity>) -> SpanData {
        let mut attributes = without_reserved_keys(&self.name, self.attributes);
        if let Some(identity) = identity {
            attributes.extend(wrapper_identity_attributes(identity));
        }
        if !self.scope.is_empty() {
            attributes.push(KeyValue::new(SCOPE_NAME_FIELD, self.scope.clone()));
        }
        attributes.push(KeyValue::new("event_kind", "span"));

        let mut events = SpanEvents::default();
        events.events = self
            .events
            .into_iter()
            .map(|event| {
                let attributes = without_reserved_keys(&event.name, event.attributes);
                Event::new(
                    Cow::Owned(event.name),
                    from_unix_nanos(event.time_unix_nanos),
                    attributes,
                    0,
                )
            })
            .collect();

        let scope = if self.scope.is_empty() {
            WRAPPER_SCOPE.to_string()
        } else {
            self.scope
        };
        SpanData {
            span_context: SpanContext::empty_context(),
            parent_span_id: SpanId::INVALID,
            parent_span_is_remote: false,
            span_kind: SpanKind::Internal,
            name: Cow::Owned(self.name),
            start_time: from_unix_nanos(self.start_unix_nanos),
            end_time: from_unix_nanos(self.end_unix_nanos),
            attributes,
            dropped_attributes_count: 0,
            events,
            links: SpanLinks::default(),
            status: self.status,
            instrumentation_scope: InstrumentationScope::builder(scope).build(),
        }
    }
}

fn without_reserved_keys(owner: &str, attributes: Vec<KeyValue>) -> Vec<KeyValue> {
    attributes
        .into_iter()
        .filter(|kv| {
            let reserved = RESERVED_KEYS.contains(&kv.key.as_str());
            if reserved {
                tracing::debug!(
                    owner,
                    key = %kv.key,
                    "dropping wrapper telemetry attribute with a core-owned key"
                );
            }
            !reserved
        })
        .collect()
}

fn from_unix_nanos(nanos: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::serialization::wrapper_span_to_log_entries;
    use serde_json::json;

    fn wrapper_span(events: Vec<WrapperSpanEvent>) -> WrapperSpan {
        WrapperSpan {
            name: "ExecuteDbDataReader".to_string(),
            scope: "Snowflake_dotnet_activity".to_string(),
            start_unix_nanos: 1_700_000_000_000_000_000,
            end_unix_nanos: 1_700_000_001_500_000_000,
            status: Status::error("SnowflakeDbException"),
            attributes: vec![KeyValue::new("db.system", "snowflake")],
            events,
        }
    }

    fn exception_event(attributes: Vec<KeyValue>) -> WrapperSpanEvent {
        WrapperSpanEvent {
            name: "exception".to_string(),
            time_unix_nanos: 1_700_000_001_000_000_000,
            attributes,
        }
    }

    fn identity() -> WrapperIdentity {
        WrapperIdentity {
            driver_name: "snowflake-connector-dotnet".to_string(),
            driver_version: "5.0.0".to_string(),
            language_runtime: ".NET".to_string(),
            language_version: "9.0.0".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn span_without_events_serializes_to_one_span_entry() {
        let span = wrapper_span(vec![]).into_span_data(None);

        let entries = wrapper_span_to_log_entries(&span, Some(42));

        assert_eq!(
            entries,
            vec![json!({
                "message": {
                    "type": "ExecuteDbDataReader",
                    "db.system": "snowflake",
                    "otel.scope.name": "Snowflake_dotnet_activity",
                    "event_kind": "span",
                    "snowflake.session.id": 42,
                    "duration_ms": 1500,
                    "status": "ERROR",
                    "status_description": "SnowflakeDbException",
                },
                "timestamp": "1700000000000",
            })]
        );
    }

    #[test]
    fn span_with_events_serializes_the_span_entry_followed_by_one_entry_per_event() {
        let span = wrapper_span(vec![exception_event(vec![
            KeyValue::new(
                "exception.type",
                "Snowflake.Data.Client.SnowflakeDbException",
            ),
            KeyValue::new("exception.errorcode", "270001"),
        ])])
        .into_span_data(None);

        let entries = wrapper_span_to_log_entries(&span, Some(42));

        assert_eq!(
            entries,
            vec![
                json!({
                    "message": {
                        "type": "ExecuteDbDataReader",
                        "db.system": "snowflake",
                        "otel.scope.name": "Snowflake_dotnet_activity",
                        "event_kind": "span",
                        "snowflake.session.id": 42,
                        "duration_ms": 1500,
                        "status": "ERROR",
                        "status_description": "SnowflakeDbException",
                    },
                    "timestamp": "1700000000000",
                }),
                json!({
                    "message": {
                        "type": "exception",
                        "db.system": "snowflake",
                        "otel.scope.name": "Snowflake_dotnet_activity",
                        "event_kind": "event",
                        "snowflake.session.id": 42,
                        "exception.type": "Snowflake.Data.Client.SnowflakeDbException",
                        "exception.errorcode": "270001",
                    },
                    "timestamp": "1700000001000",
                }),
            ]
        );
    }

    #[test]
    fn reserved_span_attributes_do_not_replace_core_values() {
        let mut span = wrapper_span(vec![]);
        span.status = Status::Ok;
        span.attributes = RESERVED_KEYS
            .iter()
            .map(|key| KeyValue::new(*key, "spoofed"))
            .chain([KeyValue::new("db.system", "snowflake")])
            .collect();

        let entries =
            wrapper_span_to_log_entries(&span.into_span_data(Some(&identity())), Some(42));

        assert_eq!(
            entries,
            vec![json!({
                "message": {
                    "type": "ExecuteDbDataReader",
                    "db.system": "snowflake",
                    "service.name": "snowflake-connector-dotnet",
                    "service.version": "5.0.0",
                    "process.runtime.name": ".NET",
                    "process.runtime.version": "9.0.0",
                    "otel.scope.name": "Snowflake_dotnet_activity",
                    "event_kind": "span",
                    "snowflake.session.id": 42,
                    "duration_ms": 1500,
                },
                "timestamp": "1700000000000",
            })]
        );
    }

    #[test]
    fn reserved_event_attributes_do_not_replace_core_values() {
        let event_attributes = RESERVED_KEYS
            .iter()
            .map(|key| KeyValue::new(*key, "spoofed"))
            .chain([KeyValue::new("exception.type", "X")])
            .collect();
        let span =
            wrapper_span(vec![exception_event(event_attributes)]).into_span_data(Some(&identity()));

        let entries = wrapper_span_to_log_entries(&span, Some(42));

        assert_eq!(
            entries[1]["message"],
            json!({
                "type": "exception",
                "db.system": "snowflake",
                "service.name": "snowflake-connector-dotnet",
                "service.version": "5.0.0",
                "process.runtime.name": ".NET",
                "process.runtime.version": "9.0.0",
                "otel.scope.name": "Snowflake_dotnet_activity",
                "event_kind": "event",
                "snowflake.session.id": 42,
                "exception.type": "X",
            })
        );
    }

    #[test]
    fn span_without_scope_sends_no_scope_name() {
        let mut span = wrapper_span(vec![]);
        span.scope = String::new();

        let span = span.into_span_data(None);

        assert_eq!(span.instrumentation_scope.name(), WRAPPER_SCOPE);
        assert!(
            span.attributes
                .iter()
                .all(|kv| kv.key.as_str() != SCOPE_NAME_FIELD)
        );
    }

    #[test]
    fn negative_timestamps_clamp_to_the_epoch() {
        let mut span = wrapper_span(vec![]);
        span.start_unix_nanos = -1;

        assert_eq!(span.into_span_data(None).start_time, UNIX_EPOCH);
    }
}
