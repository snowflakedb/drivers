//! Unified per-connection telemetry buffering for both producers.
//!
//! The driver feeds `/telemetry/send` from two producers that differ in only one
//! step — how a buffered item becomes a log entry:
//!
//! - the **span lane** ([`super::snowflake_processor`]): a driver-instrumented
//!   `SpanData` → [`span_to_log_entries`] (message built from scalar attributes);
//! - the **raw-log lane** (caller JSON forwarded by wrappers, e.g. Snowpark): a
//!   `message_json` string → parsed and embedded verbatim.
//!
//! Everything after that is identical — both build the same `{message, timestamp}`
//! shape via [`log_entry`]/[`logs_payload`] and POST through the same
//! [`send_with_token`] to the same endpoint. So both share one per-connection
//! buffer here, keyed by the connection's telemetry id. Conversion to JSON is
//! deferred to send time, so the span-end hot path only enqueues the `SpanData`.
//! The session id is read from the connection's tokens at that point and stamped
//! on span entries when known.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opentelemetry_sdk::trace::SpanData;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::flush_config::TelemetryFlushConfig;
use super::serialization::{
    log_entry, logs_payload, span_to_log_entries, wrapper_span_to_log_entries,
};
use super::session_batch::{SessionBuffer, flush_bounded, spawn_best_effort};
use super::snowflake_exporter::{SessionRegistry, extract_telemetry_id, send_with_token};
use crate::utils::sync::{MutexRecoverExt, RwLockRecoverExt};

/// Buffered records per connection before an automatic flush. One record is one
/// span or one raw-log entry (a span may expand to several log entries at send).
/// Matches the legacy drivers' `DEFAULT_FORCE_FLUSH_SIZE`.
const FLUSH_THRESHOLD: usize = 100;

/// One caller-produced telemetry entry. `message_json` is the caller's `message`
/// already JSON-encoded by the wrapper; it is parsed only at send time.
#[derive(Debug)]
pub(crate) struct RawLogEntry {
    pub(crate) message_json: String,
    pub(crate) timestamp_ms: i64,
}

impl RawLogEntry {
    /// Parse the caller's `message_json` and wrap it as a single log entry. A
    /// malformed entry falls back to sending the raw string as the message —
    /// one bad entry must never sink the whole batch, but it also shouldn't
    /// silently vanish.
    fn into_log_entries(self) -> Vec<Value> {
        let message = serde_json::from_str::<Value>(&self.message_json)
            .unwrap_or(Value::String(self.message_json));
        vec![log_entry(message, self.timestamp_ms)]
    }
}

/// One buffered telemetry record. Both variants serialize to the same
/// `{message, timestamp}` log-entry shape — only *how* differs, which is the
/// whole reason the two producers can share one buffer.
#[derive(Debug)]
pub(crate) enum TelemetryRecord {
    /// A driver-instrumented OTel span. Boxed so the enum stays pointer-sized: a
    /// `RawLog` slot doesn't carry `SpanData`'s footprint, and buffer moves/reallocs
    /// stay cheap. `SpanData` already heap-allocates its attributes, so the box is
    /// negligible next to span creation.
    Span(Box<SpanData>),
    /// A span the wrapper recorded itself. Unlike a core span, it is sent as its
    /// own entry even when it has events.
    WrapperSpan(Box<SpanData>),
    /// A caller-produced raw log entry (e.g. Snowpark).
    RawLog(RawLogEntry),
}

impl TelemetryRecord {
    fn into_log_entries(self, session_id: Option<i64>) -> Vec<Value> {
        match self {
            TelemetryRecord::Span(span) => span_to_log_entries(&span, session_id),
            TelemetryRecord::WrapperSpan(span) => wrapper_span_to_log_entries(&span, session_id),
            TelemetryRecord::RawLog(entry) => entry.into_log_entries(),
        }
    }
}

/// Per-connection telemetry buffer shared by the span lane and the raw-log lane.
/// Owns the one [`SessionBuffer`] both producers push into and the
/// [`SessionRegistry`] used to look up per-connection auth at send time. Cloneable;
/// every clone shares the same buffer and registry.
#[derive(Debug, Clone)]
pub struct SessionTelemetry {
    buffer: SessionBuffer<TelemetryRecord>,
    sessions: SessionRegistry,
    periodic_flushes: Arc<Mutex<HashMap<u64, CancellationToken>>>,
}

impl SessionTelemetry {
    /// Create a telemetry buffer over `sessions`. Registry membership is the
    /// `CLIENT_TELEMETRY_ENABLED` gate — connections are registered only when
    /// telemetry is enabled, so gating rides on membership with no second flag.
    pub fn new(sessions: SessionRegistry) -> Self {
        Self {
            buffer: SessionBuffer::new(FLUSH_THRESHOLD),
            sessions,
            periodic_flushes: Arc::default(),
        }
    }

    /// Apply a connection's flush settings: its buffer drains once `config.size`
    /// records are buffered, and every `config.interval` while the connection
    /// stays registered, so a mostly idle connection does not hold records until
    /// it closes. Called once per connection when it registers. The interval task
    /// stops when [`Self::discard_connection`] runs for the connection. No periodic
    /// task starts outside a tokio runtime.
    pub fn register_connection_for_periodic_flush(
        &self,
        telemetry_id: u64,
        config: TelemetryFlushConfig,
    ) {
        self.buffer.set_threshold(telemetry_id, config.size);
        self.start_periodic_flush(telemetry_id, config.interval);
    }

    /// Flush `telemetry_id`'s buffer every `interval`. The task ends as soon as
    /// [`Self::discard_connection`] cancels it, or at the first tick after the
    /// connection leaves the registry. Starting a task for an id that already has
    /// one cancels the earlier task. Returns `None`, and starts nothing, outside a
    /// tokio runtime.
    fn start_periodic_flush(
        &self,
        telemetry_id: u64,
        interval: Duration,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let this = self.clone();
        let stop = CancellationToken::new();
        if let Some(previous) = self
            .periodic_flushes
            .lock_recover()
            .insert(telemetry_id, stop.clone())
        {
            previous.cancel();
        }
        Some(runtime.spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                if !this.sessions.read_recover().contains_key(&telemetry_id) {
                    break;
                }
                let records = this.buffer.take(telemetry_id);
                this.send_records(telemetry_id, records).await;
            }
        }))
    }

    /// The shared session registry. Connections register on init and deregister
    /// on close.
    pub(crate) fn sessions(&self) -> &SessionRegistry {
        &self.sessions
    }

    /// Buffer one caller-produced entry. Drops silently when the connection is
    /// not registered (telemetry disabled / login incomplete). On threshold
    /// overflow the drained batch's POST is spawned best-effort.
    pub fn add_log(&self, telemetry_id: u64, message_json: String, timestamp_ms: i64) {
        if !self.is_registered(telemetry_id) {
            return;
        }
        let record = TelemetryRecord::RawLog(RawLogEntry {
            message_json,
            timestamp_ms,
        });
        if let Some(batch) = self.buffer.push(telemetry_id, record) {
            self.spawn_send(telemetry_id, batch);
        }
    }

    /// Buffer one driver-instrumented span, routed by its `snowflake.telemetry.id`
    /// attribute. A span without it, or for a connection that is not registered,
    /// doesn't belong to a live Snowflake connection and is dropped. On threshold overflow the drained batch's POST is spawned. No
    /// JSON work here — serialization is deferred to [`Self::send_records`], so
    /// the span-end hot path stays cheap.
    pub fn add_span(&self, span: SpanData) {
        let Some(telemetry_id) = extract_telemetry_id(&span.attributes) else {
            return;
        };
        if !self.sessions.read_recover().contains_key(&telemetry_id) {
            return;
        }
        if let Some(batch) = self
            .buffer
            .push(telemetry_id, TelemetryRecord::Span(Box::new(span)))
        {
            self.spawn_send(telemetry_id, batch);
        }
    }

    /// Buffer one span the wrapper recorded itself. Drops silently when the
    /// connection is not registered, as [`Self::add_log`] does, so a span sent
    /// after the connection closed is never buffered.
    pub fn add_wrapper_span(&self, telemetry_id: u64, span: SpanData) {
        if !self.is_registered(telemetry_id) {
            return;
        }
        if let Some(batch) = self
            .buffer
            .push(telemetry_id, TelemetryRecord::WrapperSpan(Box::new(span)))
        {
            self.spawn_send(telemetry_id, batch);
        }
    }

    fn is_registered(&self, telemetry_id: u64) -> bool {
        self.sessions.read_recover().contains_key(&telemetry_id)
    }

    /// Connection-close hook: flush this connection's buffer, bounded by
    /// `FLUSH_TIMEOUT` so a hung endpoint cannot stall `connection_close`. The
    /// buffer is drained synchronously before the awaited send, so it is empty by
    /// the time this returns even on timeout.
    pub async fn flush_connection(&self, telemetry_id: u64) {
        let records = self.buffer.remove_session(telemetry_id);
        flush_bounded(telemetry_id, self.send_records(telemetry_id, records)).await;
    }

    /// Final cleanup once a connection is deregistered: stops its periodic flush,
    /// drops its flush threshold, and drops any record buffered since
    /// [`Self::flush_connection`], so a late span cannot leave a buffer behind.
    pub fn discard_connection(&self, telemetry_id: u64) {
        if let Some(stop) = self.periodic_flushes.lock_recover().remove(&telemetry_id) {
            stop.cancel();
        }
        drop(self.buffer.remove_session(telemetry_id));
    }

    /// Drain every connection best-effort. Backs the span processor's `force_flush`
    /// (tracer-provider shutdown); the authoritative, awaited flush is
    /// [`Self::flush_connection`] on connection close.
    pub(crate) fn force_flush_all(&self) {
        for (telemetry_id, records) in self.buffer.drain_all() {
            if !records.is_empty() {
                self.spawn_send(telemetry_id, records);
            }
        }
    }

    /// Serialize a connection's records into one `/telemetry/send` body and POST
    /// it. Empty batch (or all entries dropped as malformed) → no HTTP. Records
    /// are converted here, at send — not at enqueue. The batch is dropped if the
    /// connection is unregistered or has no token: best-effort, no retry.
    async fn send_records(&self, telemetry_id: u64, records: Vec<TelemetryRecord>) {
        if records.is_empty() {
            return;
        }
        let session = {
            let sessions = self.sessions.read_recover();
            sessions.get(&telemetry_id).cloned()
        };
        let Some(session) = session else {
            tracing::debug!(
                telemetry_id,
                "No registered connection for telemetry; dropping batch"
            );
            return;
        };
        let session_id = session.session_id().await;
        let logs: Vec<Value> = records
            .into_iter()
            .flat_map(|record| record.into_log_entries(session_id))
            .collect();
        if logs.is_empty() {
            return;
        }
        tracing::debug!(
            telemetry_id,
            entries = logs.len(),
            "flushing telemetry batch"
        );
        let payload = logs_payload(logs);
        let _ = send_with_token(session.as_ref(), &payload).await;
    }

    /// Fire-and-forget the POST of an already-drained batch (no-op outside a
    /// tokio runtime). Threshold overflow / shutdown must not block the caller.
    fn spawn_send(&self, telemetry_id: u64, records: Vec<TelemetryRecord>) {
        let this = self.clone();
        spawn_best_effort(async move {
            this.send_records(telemetry_id, records).await;
        });
    }

    #[cfg(test)]
    pub(crate) fn buffer_len(&self, telemetry_id: u64) -> usize {
        self.buffer.len(telemetry_id)
    }

    #[cfg(test)]
    pub(crate) fn has_periodic_flush(&self, telemetry_id: u64) -> bool {
        self.periodic_flushes
            .lock_recover()
            .get(&telemetry_id)
            .is_some_and(|stop| !stop.is_cancelled())
    }

    #[cfg(test)]
    pub(crate) fn buffered_record_count(&self) -> usize {
        self.buffer.total_len()
    }

    #[cfg(test)]
    pub(crate) fn buffered_spans(&self, telemetry_id: u64) -> Vec<SpanData> {
        self.buffer.with_entries(telemetry_id, |entries| {
            entries
                .iter()
                .filter_map(|record| match record {
                    TelemetryRecord::Span(span) | TelemetryRecord::WrapperSpan(span) => {
                        Some(span.as_ref().clone())
                    }
                    TelemetryRecord::RawLog(_) => None,
                })
                .collect()
        })
    }

    #[cfg(test)]
    pub(crate) fn raw_log_messages(&self, telemetry_id: u64) -> Vec<String> {
        self.buffer.with_entries(telemetry_id, |entries| {
            entries
                .iter()
                .filter_map(|record| match record {
                    TelemetryRecord::RawLog(entry) => Some(entry.message_json.clone()),
                    TelemetryRecord::Span(_) | TelemetryRecord::WrapperSpan(_) => None,
                })
                .collect()
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::rest_parameters::QueryParameters;
    use crate::rest::snowflake::SessionTokens;
    use crate::sensitive::SensitiveString;
    use crate::telemetry::TELEMETRY_ID_FIELD;
    use opentelemetry::InstrumentationScope;
    use opentelemetry::KeyValue;
    use opentelemetry::trace::{
        SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState,
    };
    use std::collections::HashMap;
    use std::sync::{Arc, RwLock};
    use std::time::UNIX_EPOCH;

    use super::super::snowflake_exporter::ExporterSession;
    use crate::apis::database_driver_v1::session::HostSession;

    pub(crate) fn exporter_session(server_url: &str) -> Arc<ExporterSession> {
        use crate::config::rest_parameters::test_fixtures::test_client_info;
        let tokens = SessionTokens {
            session_token: SensitiveString::from("test_token"),
            master_token: SensitiveString::from("master_token"),
            session_id: Some(1),
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        };
        Arc::new(ExporterSession {
            client: reqwest::Client::new(),
            query_parameters: QueryParameters {
                server_url: server_url.to_string(),
                client_info: test_client_info(),
                log_max_query_length: 80,
                log_query_text: false,
                log_query_parameters: false,
                include_retry_reason: false,
                external_session_id: None,
                service_name: None,
                dpop_key: None,
            },
            session: Arc::new(HostSession::new(tokens)),
            session_parameters: Default::default(),
        })
    }

    pub(crate) fn registry_with_all(telemetry_ids: &[u64]) -> SessionRegistry {
        let map = telemetry_ids
            .iter()
            .map(|id| (*id, exporter_session("http://127.0.0.1:1")))
            .collect();
        Arc::new(RwLock::new(map))
    }

    fn registry_with(telemetry_id: u64) -> SessionRegistry {
        let mut map = HashMap::new();
        // A dead port: any send attempt fails fast (connection refused) and is
        // swallowed. These tests assert buffering/drain, never a successful POST.
        map.insert(telemetry_id, exporter_session("http://127.0.0.1:1"));
        Arc::new(RwLock::new(map))
    }

    fn test_span(telemetry_id: Option<u64>) -> SpanData {
        let mut attributes = vec![];
        if let Some(id) = telemetry_id {
            attributes.push(KeyValue::new(TELEMETRY_ID_FIELD, id.to_string()));
        }
        SpanData {
            span_context: SpanContext::new(
                TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").unwrap(),
                SpanId::from_hex("0102030405060708").unwrap(),
                TraceFlags::SAMPLED,
                false,
                TraceState::default(),
            ),
            parent_span_id: SpanId::INVALID,
            parent_span_is_remote: false,
            span_kind: SpanKind::Internal,
            name: "test_span".into(),
            start_time: UNIX_EPOCH + std::time::Duration::from_millis(1700000000000),
            end_time: UNIX_EPOCH + std::time::Duration::from_millis(1700000001000),
            attributes,
            dropped_attributes_count: 0,
            events: Default::default(),
            links: Default::default(),
            status: Status::Ok,
            instrumentation_scope: InstrumentationScope::builder("test").build(),
        }
    }

    #[test]
    fn should_buffer_raw_log_for_registered_connection() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_log(1, r#"{"type":"ct"}"#.to_string(), 1700000000000);
        assert_eq!(t.buffer_len(1), 1);
    }

    #[test]
    fn should_buffer_wrapper_span_for_registered_connection() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_wrapper_span(1, test_span(None));
        assert_eq!(t.buffer_len(1), 1);
    }

    #[test]
    fn should_drop_wrapper_span_for_unregistered_connection() {
        let t = SessionTelemetry::new(Arc::new(RwLock::new(HashMap::new())));
        t.add_wrapper_span(1, test_span(None));
        assert_eq!(t.buffered_record_count(), 0);
    }

    #[test]
    fn should_drop_raw_log_for_unregistered_connection() {
        let t = SessionTelemetry::new(Arc::new(RwLock::new(HashMap::new())));
        t.add_log(1, r#"{"type":"ct"}"#.to_string(), 1700000000000);
        assert_eq!(t.buffer_len(1), 0);
    }

    #[test]
    fn should_buffer_span_with_telemetry_id() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_span(test_span(Some(1)));
        assert_eq!(t.buffer_len(1), 1);
    }

    #[test]
    fn should_drop_span_for_unregistered_connection() {
        let t = SessionTelemetry::new(Arc::new(RwLock::new(HashMap::new())));
        t.add_span(test_span(Some(1)));
        assert_eq!(t.buffer_len(1), 0);
    }

    #[test]
    fn should_drop_late_span_after_connection_is_deregistered() {
        let registry = registry_with(1);
        let t = SessionTelemetry::new(registry.clone());
        t.add_span(test_span(Some(1)));
        registry.write().unwrap().remove(&1);

        t.discard_connection(1);
        t.add_span(test_span(Some(1)));

        assert_eq!(t.buffer_len(1), 0);
    }

    #[tokio::test]
    async fn should_stop_periodic_flush_task_on_discard_connection() {
        let t = SessionTelemetry::new(registry_with(1));
        t.register_connection_for_periodic_flush(
            1,
            TelemetryFlushConfig {
                size: FLUSH_THRESHOLD,
                interval: Duration::from_secs(3600),
            },
        );
        let stop = t.periodic_flushes.lock_recover().get(&1).cloned().unwrap();
        assert!(!stop.is_cancelled());

        t.discard_connection(1);

        assert!(stop.is_cancelled());
        assert!(t.periodic_flushes.lock_recover().is_empty());
    }

    #[tokio::test]
    async fn should_end_periodic_flush_task_once_connection_leaves_the_registry() {
        let registry = registry_with(1);
        let t = SessionTelemetry::new(registry.clone());
        let handle = t
            .start_periodic_flush(1, Duration::from_millis(10))
            .unwrap();

        registry.write().unwrap().remove(&1);

        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("the periodic flush should end once its connection is gone")
            .unwrap();
    }

    #[tokio::test]
    async fn should_cancel_the_previous_periodic_flush_when_started_again() {
        let t = SessionTelemetry::new(registry_with(1));
        let hour = Duration::from_secs(3600);
        t.start_periodic_flush(1, hour).unwrap();
        let first = t.periodic_flushes.lock_recover().get(&1).cloned().unwrap();

        t.start_periodic_flush(1, hour).unwrap();

        let flushes = t.periodic_flushes.lock_recover();
        assert!(first.is_cancelled());
        assert_eq!(flushes.len(), 1);
        assert!(!flushes[&1].is_cancelled());
    }

    #[test]
    fn should_start_no_periodic_flush_outside_a_runtime() {
        let t = SessionTelemetry::new(registry_with(1));

        assert!(
            t.start_periodic_flush(1, Duration::from_secs(3600))
                .is_none()
        );
        assert!(t.periodic_flushes.lock_recover().is_empty());
    }

    #[test]
    fn should_drop_span_without_telemetry_id() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_span(test_span(None));
        assert_eq!(t.buffer_len(1), 0);
    }

    #[test]
    fn should_buffer_span_and_raw_log_in_one_connection_buffer() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_span(test_span(Some(1)));
        t.add_log(1, r#"{"type":"ct"}"#.to_string(), 1700000000000);
        assert_eq!(t.buffer_len(1), 2, "span + raw-log share one buffer");
    }

    #[test]
    fn should_drain_buffer_at_flush_threshold() {
        let t = SessionTelemetry::new(registry_with(1));
        for _ in 0..FLUSH_THRESHOLD {
            t.add_log(1, r#"{"type":"ct"}"#.to_string(), 1700000000000);
        }
        // Reaching the threshold drains the buffer synchronously (the spawned
        // POST is a no-op here — no tokio runtime — but the drain is what we assert).
        assert_eq!(t.buffer_len(1), 0, "buffer must drain at threshold");
    }

    #[tokio::test]
    async fn should_swap_and_clear_on_flush_connection() {
        let t = SessionTelemetry::new(registry_with(1));
        t.add_log(1, r#"{"type":"a"}"#.to_string(), 1700000000000);
        t.add_span(test_span(Some(1)));
        assert_eq!(t.buffer_len(1), 2);

        // Send fails against the dead port, but the batch is taken first.
        t.flush_connection(1).await;
        assert_eq!(t.buffer_len(1), 0, "flush must swap-and-clear");
    }

    #[tokio::test]
    async fn should_be_noop_on_empty_flush_connection() {
        let t = SessionTelemetry::new(registry_with(1));
        t.flush_connection(1).await;
        assert_eq!(t.buffer_len(1), 0);
    }

    #[test]
    fn raw_log_entry_serializes_timestamp_as_string_and_preserves_nesting() {
        let entry = RawLogEntry {
            message_json: r#"{"type":"ct","value":42,"nested":{"k":true}}"#.to_string(),
            timestamp_ms: 1700000000123,
        };
        let logs = entry.into_log_entries();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0]["timestamp"], "1700000000123");
        let msg = &logs[0]["message"];
        assert_eq!(msg["type"], "ct");
        assert_eq!(msg["value"], 42); // JSON number, not "42"
        assert_eq!(msg["nested"]["k"], true);
    }

    #[test]
    fn raw_log_entry_falls_back_to_string_for_malformed_json() {
        let entry = RawLogEntry {
            message_json: "not valid json".to_string(),
            timestamp_ms: 1700000000000,
        };
        let logs = entry.into_log_entries();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0]["message"], "not valid json");
        assert_eq!(logs[0]["timestamp"], "1700000000000");
    }
}
