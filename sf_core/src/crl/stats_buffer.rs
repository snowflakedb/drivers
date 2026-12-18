use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::telemetry::session_telemetry::SessionTelemetry;
use crate::utils::sync::MutexRecoverExt;

/// Matches JDBC `PreSessionTelemetryClient.MAX_BUFFER_SIZE`.
const CAP: usize = 1000;

/// One `client_crl_stats` event. Absent fields are stages this attempt did not reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CrlStat {
    pub url: String,
    pub crl_bytes: Option<i64>,
    pub revoked_certificates: Option<i64>,
    pub download_time_ms: Option<i64>,
    pub parse_time_ms: Option<i64>,
    timestamp_ms: i64,
}

/// One `client_tcp_retransmits` event, summing the TCP connections a login opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TcpRetransmitStat {
    pub connections: usize,
    pub lossy_connections: usize,
    pub retransmits: u64,
    /// `segments` on Linux, `bytes` on macOS.
    pub retransmit_unit: &'static str,
    pub min_mss: u32,
    pub prefer_post_quantum: bool,
    pub post_quantum_hello_retry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parked {
    Crl(CrlStat),
    Tcp {
        stat: TcpRetransmitStat,
        timestamp_ms: i64,
    },
    PostQuantumHelloRetry {
        timestamp_ms: i64,
    },
}

enum State {
    Buffering {
        pending: Vec<Parked>,
    },
    Attached {
        telemetry_id: u64,
        telemetry: SessionTelemetry,
    },
    Discarded,
}

/// Telemetry events recorded before a session exists (such as `client_crl_stats`,
/// `client_tcp_retransmits`, and `client_tls_post_quantum_hello_retry`), for one
/// connection or every connection that shares its client. [`super::ConnectionCrl`]
/// clones share this buffer. A discarded buffer drops later records until a
/// session attaches.
#[derive(Clone)]
pub(crate) struct PreSessionStatsBuffer {
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for PreSessionStatsBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &*self.state.lock_recover() {
            State::Buffering { pending } => {
                write!(f, "PreSessionStatsBuffer::Buffering({})", pending.len())
            }
            State::Attached { telemetry_id, .. } => {
                write!(f, "PreSessionStatsBuffer::Attached({telemetry_id})")
            }
            State::Discarded => f.write_str("PreSessionStatsBuffer::Discarded"),
        }
    }
}

impl PreSessionStatsBuffer {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::Buffering {
                pending: Vec::new(),
            })),
        }
    }

    pub(crate) fn record(
        &self,
        url: &str,
        crl_bytes: Option<i64>,
        revoked_certificates: Option<i64>,
        download_time_ms: Option<i64>,
        parse_time_ms: Option<i64>,
    ) {
        let stat = CrlStat {
            url: telemetry_url(url),
            crl_bytes,
            revoked_certificates,
            download_time_ms,
            parse_time_ms,
            timestamp_ms: now_ms(),
        };
        self.park_or_send(Parked::Crl(stat));
    }

    pub(crate) fn record_tcp(&self, stat: TcpRetransmitStat) {
        self.park_or_send(Parked::Tcp {
            stat,
            timestamp_ms: now_ms(),
        });
    }

    pub(crate) fn record_post_quantum_hello_retry(&self) {
        self.park_or_send(Parked::PostQuantumHelloRetry {
            timestamp_ms: now_ms(),
        });
    }

    fn park_or_send(&self, record: Parked) {
        let mut state = self.state.lock_recover();
        match &mut *state {
            State::Buffering { pending } => {
                if pending.len() < CAP {
                    pending.push(record);
                }
            }
            State::Attached {
                telemetry_id,
                telemetry,
            } => {
                let (telemetry_id, telemetry) = (*telemetry_id, telemetry.clone());
                drop(state);
                push(&telemetry, telemetry_id, &record);
            }
            State::Discarded => {}
        }
    }

    /// Sends parked events and later records to this session, replacing any
    /// earlier session or discard. Only telemetry-enabled connections call
    /// this, so a shared client's buffer follows the latest of them.
    pub(crate) fn flush_to(&self, telemetry: &SessionTelemetry, telemetry_id: u64) {
        let previous = std::mem::replace(
            &mut *self.state.lock_recover(),
            State::Attached {
                telemetry_id,
                telemetry: telemetry.clone(),
            },
        );
        if let State::Buffering { pending } = previous {
            for record in pending {
                push(telemetry, telemetry_id, &record);
            }
        }
    }

    /// Drops parked events and ignores later records until a session attaches.
    /// Used when a connection's server left `CLIENT_TELEMETRY_ENABLED` off; a
    /// buffer already attached to another session stays attached.
    pub(crate) fn discard(&self) {
        let mut state = self.state.lock_recover();
        if !matches!(*state, State::Attached { .. }) {
            *state = State::Discarded;
        }
    }

    #[cfg(test)]
    pub(crate) fn pending(&self) -> Vec<Parked> {
        match &*self.state.lock_recover() {
            State::Buffering { pending } => pending.clone(),
            State::Attached { .. } | State::Discarded => Vec::new(),
        }
    }
}

fn telemetry_url(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return crate::logging::sanitize_config_url_for_log(url).into_owned();
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.into()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn push(telemetry: &SessionTelemetry, telemetry_id: u64, record: &Parked) {
    match record {
        Parked::Crl(stat) => push_crl(telemetry, telemetry_id, stat),
        Parked::Tcp { stat, timestamp_ms } => {
            push_tcp(telemetry, telemetry_id, stat, *timestamp_ms)
        }
        Parked::PostQuantumHelloRetry { timestamp_ms } => {
            push_post_quantum_hello_retry(telemetry, telemetry_id, *timestamp_ms)
        }
    }
}

fn push_crl(telemetry: &SessionTelemetry, telemetry_id: u64, stat: &CrlStat) {
    let mut message = serde_json::json!({
        "type": "client_crl_stats",
        "crl_url": stat.url,
    });
    if let Some(crl_bytes) = stat.crl_bytes {
        message["crl_bytes"] = serde_json::json!(crl_bytes);
    }
    if let Some(download_time_ms) = stat.download_time_ms {
        message["crl_download_time_ms"] = serde_json::json!(download_time_ms);
    }
    if let Some(revoked_certificates) = stat.revoked_certificates {
        message["crl_revoked_certificates"] = serde_json::json!(revoked_certificates);
    }
    if let Some(parse_time_ms) = stat.parse_time_ms {
        message["crl_parse_time_ms"] = serde_json::json!(parse_time_ms);
    }
    telemetry.add_log(telemetry_id, message.to_string(), stat.timestamp_ms);
}

fn push_tcp(
    telemetry: &SessionTelemetry,
    telemetry_id: u64,
    stat: &TcpRetransmitStat,
    timestamp_ms: i64,
) {
    let message = serde_json::json!({
        "type": "client_tcp_retransmits",
        "connections": stat.connections,
        "lossy_connections": stat.lossy_connections,
        "retransmits": stat.retransmits,
        "retransmit_unit": stat.retransmit_unit,
        "min_mss": stat.min_mss,
        "prefer_post_quantum": stat.prefer_post_quantum,
        "post_quantum_hello_retry": stat.post_quantum_hello_retry,
    });
    telemetry.add_log(telemetry_id, message.to_string(), timestamp_ms);
}

fn push_post_quantum_hello_retry(
    telemetry: &SessionTelemetry,
    telemetry_id: u64,
    timestamp_ms: i64,
) {
    let message = serde_json::json!({
        "type": "client_tls_post_quantum_hello_retry",
    });
    telemetry.add_log(telemetry_id, message.to_string(), timestamp_ms);
}

#[cfg(test)]
pub(crate) fn disconnected_session_telemetry(telemetry_id: u64) -> SessionTelemetry {
    use crate::apis::database_driver_v1::session::HostSession;
    use crate::config::rest_parameters::QueryParameters;
    use crate::config::rest_parameters::test_fixtures::test_client_info;
    use crate::rest::snowflake::SessionTokens;
    use crate::sensitive::SensitiveString;
    use crate::telemetry::snowflake_exporter::ExporterSession;
    use std::collections::HashMap;
    use std::sync::RwLock;

    let tokens = SessionTokens {
        session_token: SensitiveString::from("test_token"),
        master_token: SensitiveString::from("master_token"),
        session_id: Some(1),
        session_expires_at: None,
        master_expires_at: None,
        master_validity: None,
    };
    let session = Arc::new(ExporterSession {
        client: reqwest::Client::new(),
        query_parameters: QueryParameters {
            server_url: "http://127.0.0.1:1".to_string(),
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
    });
    let mut map = HashMap::new();
    map.insert(telemetry_id, session);
    SessionTelemetry::new(Arc::new(RwLock::new(map)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record_sample(buffer: &PreSessionStatsBuffer, url: &str) {
        buffer.record(url, Some(123), Some(1), Some(100), Some(25));
    }

    #[test]
    fn should_buffer_crl_stats_until_flush() {
        let buffer = PreSessionStatsBuffer::new();
        let url = "https://snowflake.com/ca.crl";
        record_sample(&buffer, url);
        assert_eq!(buffer.pending().len(), 1);

        let telemetry = disconnected_session_telemetry(1);
        buffer.flush_to(&telemetry, 1);
        assert!(buffer.pending().is_empty());
        let message = flushed_message(&telemetry, 1);
        assert_eq!(message["type"], "client_crl_stats");
        assert_eq!(message["crl_url"], url);
        assert_eq!(message["crl_bytes"], 123);
        assert_eq!(message["crl_revoked_certificates"], 1);
        assert_eq!(message["crl_download_time_ms"], 100);
        assert_eq!(message["crl_parse_time_ms"], 25);
        buffer.flush_to(&telemetry, 1);
        assert_eq!(telemetry.buffer_len(1), 1);
    }

    #[test]
    fn should_drop_crl_stats_past_the_cap() {
        let buffer = PreSessionStatsBuffer::new();
        for i in 0..(CAP + 1) {
            record_sample(&buffer, &format!("https://snowflake.com/{i}.crl"));
        }
        assert_eq!(buffer.pending().len(), CAP);
    }

    #[test]
    fn should_send_later_crl_stats_to_the_attached_session() {
        let buffer = PreSessionStatsBuffer::new();
        let telemetry = disconnected_session_telemetry(7);
        buffer.flush_to(&telemetry, 7);
        let url = "https://snowflake.com/ca.crl";
        record_sample(&buffer, url);
        assert!(buffer.pending().is_empty());
        assert_eq!(flushed_message(&telemetry, 7)["crl_url"], url);
    }

    #[test]
    fn should_discard_stats_instead_of_sending() {
        let buffer = PreSessionStatsBuffer::new();
        record_sample(&buffer, "https://snowflake.com/ca.crl");
        buffer.discard();
        record_sample(&buffer, "https://snowflake.com/later.crl");
        let telemetry = disconnected_session_telemetry(1);
        buffer.flush_to(&telemetry, 1);
        assert!(buffer.pending().is_empty());
        assert_eq!(telemetry.buffer_len(1), 0);

        let after_attach = "https://snowflake.com/after-attach.crl";
        record_sample(&buffer, after_attach);
        assert_eq!(flushed_message(&telemetry, 1)["crl_url"], after_attach);
    }

    #[test]
    fn should_send_later_crl_stats_to_the_latest_attached_session() {
        let buffer = PreSessionStatsBuffer::new();
        let first = disconnected_session_telemetry(1);
        let second = disconnected_session_telemetry(2);
        buffer.flush_to(&first, 1);
        buffer.flush_to(&second, 2);
        let url = "https://snowflake.com/ca.crl";
        record_sample(&buffer, url);
        assert_eq!(first.buffer_len(1), 0);
        assert_eq!(flushed_message(&second, 2)["crl_url"], url);
    }

    #[test]
    fn should_keep_an_attached_buffer_attached_on_discard() {
        let buffer = PreSessionStatsBuffer::new();
        let telemetry = disconnected_session_telemetry(4);
        buffer.flush_to(&telemetry, 4);
        buffer.discard();
        let url = "https://snowflake.com/ca.crl";
        record_sample(&buffer, url);
        assert_eq!(flushed_message(&telemetry, 4)["crl_url"], url);
    }

    #[test]
    fn should_park_tcp_retransmit_stats_until_flush() {
        let buffer = PreSessionStatsBuffer::new();
        buffer.record_tcp(TcpRetransmitStat {
            connections: 2,
            lossy_connections: 1,
            retransmits: 3,
            retransmit_unit: "segments",
            min_mss: 1380,
            prefer_post_quantum: false,
            post_quantum_hello_retry: true,
        });
        assert!(matches!(buffer.pending().as_slice(), [Parked::Tcp { .. }]));
        let telemetry = disconnected_session_telemetry(1);
        assert_eq!(telemetry.buffer_len(1), 0);
        buffer.flush_to(&telemetry, 1);
        assert_eq!(
            flushed_message(&telemetry, 1),
            serde_json::json!({
                "type": "client_tcp_retransmits",
                "connections": 2,
                "lossy_connections": 1,
                "retransmits": 3,
                "retransmit_unit": "segments",
                "min_mss": 1380,
                "prefer_post_quantum": false,
                "post_quantum_hello_retry": true,
            })
        );
    }

    #[test]
    fn should_park_post_quantum_hello_retry_until_flush() {
        let buffer = PreSessionStatsBuffer::new();
        buffer.record_post_quantum_hello_retry();
        assert!(matches!(
            buffer.pending().as_slice(),
            [Parked::PostQuantumHelloRetry { .. }]
        ));
        let telemetry = disconnected_session_telemetry(1);
        assert_eq!(telemetry.buffer_len(1), 0);
        buffer.flush_to(&telemetry, 1);
        assert_eq!(
            flushed_message(&telemetry, 1),
            serde_json::json!({
                "type": "client_tls_post_quantum_hello_retry",
            })
        );
    }

    #[test]
    fn should_omit_crl_stat_fields_the_attempt_did_not_reach() {
        let buffer = PreSessionStatsBuffer::new();
        buffer.record(
            "https://snowflake.com/bad.crl",
            Some(40),
            None,
            Some(12),
            None,
        );
        let telemetry = disconnected_session_telemetry(1);
        buffer.flush_to(&telemetry, 1);
        let message = flushed_message(&telemetry, 1);
        assert_eq!(message["crl_url"], "https://snowflake.com/bad.crl");
        assert_eq!(message["crl_bytes"], 40);
        assert_eq!(message["crl_download_time_ms"], 12);
        assert!(message.get("crl_parse_time_ms").is_none());
        assert!(message.get("crl_revoked_certificates").is_none());
    }

    #[test]
    fn should_send_only_scheme_host_and_path_of_the_crl_url() {
        let buffer = PreSessionStatsBuffer::new();
        record_sample(
            &buffer,
            "https://user:secret@crl.example.com:8443/ca.crl?token=abc#frag",
        );
        let telemetry = disconnected_session_telemetry(1);
        buffer.flush_to(&telemetry, 1);
        assert_eq!(
            flushed_message(&telemetry, 1)["crl_url"],
            "https://crl.example.com:8443/ca.crl"
        );
    }

    fn flushed_message(telemetry: &SessionTelemetry, telemetry_id: u64) -> serde_json::Value {
        let messages = telemetry.raw_log_messages(telemetry_id);
        let [message] = messages.as_slice() else {
            panic!("expected one flushed telemetry log, got {messages:?}");
        };
        serde_json::from_str(message).unwrap_or_else(|err| {
            panic!("flushed telemetry log is not json: {err}; body={message}")
        })
    }
}
