pub mod environment;
pub mod flush_config;
pub mod foreign_span_processor;
pub mod types;

// These modules are public for integration tests but are not part of the stable API.
#[doc(hidden)]
pub mod serialization;
// Internal machinery shared by both telemetry lanes (span + raw-log).
pub(crate) mod session_batch;
// Unified per-connection buffer both lanes push into (public for integration tests).
#[doc(hidden)]
pub mod session_telemetry;
#[doc(hidden)]
pub mod snowflake_exporter;
#[doc(hidden)]
pub mod snowflake_processor;
pub mod wrapper_span;

pub mod os_details;
pub mod platform_detection;

use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Log-entry key for the Snowflake session id. The span lane writes it into
/// each entry at send time from the connection's session tokens and omits it
/// when the connection never learned a session id.
pub const SESSION_ID_FIELD: &str = "snowflake.session.id";

/// Span attribute key for the connection's telemetry id (its handle id). Read
/// by the processor to route spans to the right connection and dropped before
/// the entry is sent. The [`snowflake_op_span!`] macro stamps the same string
/// as a literal field name (it has to — `tracing::info_span!` requires field
/// names at macro-expansion time, not runtime values), so any rename here must
/// be mirrored in the macro.
pub const TELEMETRY_ID_FIELD: &str = "snowflake.telemetry.id";

/// Attribute keys and event names the `record_*` helpers emit. The allowlist of
/// [`foreign_span_processor`] reads the same constants.
pub(crate) mod names {
    pub const SERVICE_NAME: &str = "service.name";
    pub const SERVICE_VERSION: &str = "service.version";
    pub const PROCESS_RUNTIME_NAME: &str = "process.runtime.name";
    pub const PROCESS_RUNTIME_VERSION: &str = "process.runtime.version";
    pub const PROCESS_RUNTIME_COMPILER: &str = "process.runtime.compiler";
    pub const OS_TYPE: &str = "os.type";
    pub const OS_VERSION: &str = "os.version";
    pub const HOST_ARCH: &str = "host.arch";
    pub const API_METHOD: &str = "api_method";
    pub const API_ARGUMENTS: &str = "api_arguments";
    pub const EXCEPTION_TYPE: &str = "exception.type";
    pub const EXCEPTION_SOURCE: &str = "exception.source";

    pub const EVENT_SESSION_INIT: &str = "session_init";
    pub const EVENT_API_CALL: &str = "api_call";
    pub const EVENT_EXCEPTION: &str = "exception";
    pub const EVENT_STAGE_BINDING_DISABLED: &str = "stage_binding_disabled";
}

/// Build a bounded span for a single FFI / driver operation tagged with the
/// owning connection's telemetry id. Each entry-point method opens one of these
/// and lets it end with the operation — there is no long-lived parent span.
///
/// `$telemetry_id` must be `Option<u64>`. When `None` (handle unknown, login
/// not yet completed, mid-teardown) the macro returns `Span::none()` so the
/// span is silently disabled rather than stamped with a sentinel that could
/// collide with a real id and route telemetry to the wrong connection.
///
/// `event_kind = "span"` is stamped so downstream consumers can distinguish
/// per-operation span records from event records (`session_init`, `api_call`,
/// `exception`) that share the same `/telemetry/send` payload shape.
///
/// The `"snowflake.telemetry.id"` literal must match [`TELEMETRY_ID_FIELD`].
#[macro_export]
macro_rules! snowflake_op_span {
    ($name:expr, $telemetry_id:expr) => {
        match $telemetry_id {
            ::std::option::Option::Some(id) => ::tracing::info_span!(
                $name,
                "db.system" = "snowflake",
                "snowflake.telemetry.id" = id,
                "event_kind" = "span",
            ),
            ::std::option::Option::None => ::tracing::Span::none(),
        }
    };
}

/// Record a session_init event on the **current** tracing span.
///
/// The caller must have entered a span tagged with `snowflake.telemetry.id`
/// (e.g. one built by [`snowflake_op_span!`]) before calling this. Uses
/// `OpenTelemetrySpanExt::add_event` (rather than `tracing::event!`) because
/// events with dotted field names (e.g. `service.name`) are not supported by
/// the `event!` macro, and because
/// `Span::current().context().span().add_event(...)` operates on a detached
/// `SpanRef` and does not mutate the underlying tracing span.
pub fn record_session_init(env: &environment::EnvironmentInfo) {
    let span = tracing::Span::current();
    let mut attrs = vec![
        opentelemetry::KeyValue::new(names::SERVICE_NAME, env.driver_name.clone()),
        opentelemetry::KeyValue::new(names::SERVICE_VERSION, env.driver_version.clone()),
        opentelemetry::KeyValue::new(names::PROCESS_RUNTIME_NAME, env.language_runtime.clone()),
        opentelemetry::KeyValue::new(names::PROCESS_RUNTIME_VERSION, env.language_version.clone()),
        opentelemetry::KeyValue::new(names::OS_TYPE, env.os_name.clone()),
        opentelemetry::KeyValue::new(names::OS_VERSION, env.os_version.clone()),
        opentelemetry::KeyValue::new(names::HOST_ARCH, env.os_architecture.clone()),
    ];
    if let Some(ref compiler) = env.language_compiler {
        attrs.push(opentelemetry::KeyValue::new(
            names::PROCESS_RUNTIME_COMPILER,
            compiler.clone(),
        ));
    }
    span.add_event(names::EVENT_SESSION_INIT, attrs);
}

/// Wrapper identity as the span attributes that describe the wrapper's runtime.
pub fn wrapper_identity_attributes(
    identity: &crate::apis::database_driver_v1::connection::WrapperIdentity,
) -> Vec<opentelemetry::KeyValue> {
    let mut attributes = vec![
        opentelemetry::KeyValue::new(names::SERVICE_NAME, identity.driver_name.clone()),
        opentelemetry::KeyValue::new(names::SERVICE_VERSION, identity.driver_version.clone()),
        opentelemetry::KeyValue::new(
            names::PROCESS_RUNTIME_NAME,
            identity.language_runtime.clone(),
        ),
        opentelemetry::KeyValue::new(
            names::PROCESS_RUNTIME_VERSION,
            identity.language_version.clone(),
        ),
    ];
    if let Some(ref compiler) = identity.language_compiler {
        attributes.push(opentelemetry::KeyValue::new(
            names::PROCESS_RUNTIME_COMPILER,
            compiler.clone(),
        ));
    }
    attributes
}

/// Stamp wrapper identity fields as span attributes on the **current** span.
///
/// Called before [`record_api_call`] / [`record_exception`] so that the span
/// attributes (and therefore all events on that span) carry the identity.
/// No-ops on a disabled (noop) span, so it is safe to call unconditionally.
pub fn record_wrapper_identity_on_span(
    identity: &crate::apis::database_driver_v1::connection::WrapperIdentity,
) {
    let span = tracing::Span::current();
    for attribute in wrapper_identity_attributes(identity) {
        span.set_attribute(attribute.key, attribute.value);
    }
}

/// Record an api_call event on the **current** tracing span.
///
/// `passed_arguments` are the names of the arguments the caller explicitly
/// passed to the API method (names only — never values, defaults omitted).
/// When non-empty they are attached as a comma-joined `api_arguments`
/// attribute so the serialized payload stays a flat string.
pub fn record_api_call(api_method: &str, passed_arguments: &[String]) {
    let mut attrs = vec![opentelemetry::KeyValue::new(
        names::API_METHOD,
        api_method.to_string(),
    )];
    if !passed_arguments.is_empty() {
        attrs.push(opentelemetry::KeyValue::new(
            names::API_ARGUMENTS,
            passed_arguments.join(","),
        ));
    }
    tracing::Span::current().add_event(names::EVENT_API_CALL, attrs);
}

/// Record an exception event on the **current** tracing span.
pub fn record_exception(exception_type: &str, error_source: &str) {
    tracing::Span::current().add_event(
        names::EVENT_EXCEPTION,
        vec![
            opentelemetry::KeyValue::new(names::EXCEPTION_TYPE, exception_type.to_string()),
            opentelemetry::KeyValue::new(names::EXCEPTION_SOURCE, error_source.to_string()),
        ],
    );
}

/// Record a stage_binding_disabled event on the **current** tracing span.
///
/// [`crate::stage_binding::StageBindingFlags`] is sticky per connection, so this
/// fires once per connection — the first `CREATE STAGE` failure for the
/// session-scoped bind stage — not once per statement that subsequently falls
/// back to inline JSON bindings.
pub fn record_stage_binding_disabled() {
    tracing::Span::current().add_event(names::EVENT_STAGE_BINDING_DISABLED, Vec::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_stage_binding_disabled_does_not_panic_without_a_span() {
        record_stage_binding_disabled();
    }
}
