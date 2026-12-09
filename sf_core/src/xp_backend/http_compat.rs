use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    BackendCancelOutcome, BackendCancelTarget, BackendError, BackendQueryOptions, BackendResult,
    SnowflakeBackend, error_codes,
};
use crate::rest::snowflake::{QueryExecutionMode, QueryInput};

const MONITORING_QUERIES_PREFIX: &str = "/monitoring/queries/";
const ABORT_REQUEST_PATH: &str = "/queries/v1/abort-request";
const QUERY_REQUEST_PATH: &str = "/queries/v1/query-request";

const HONORED_QUERY_REQUEST_FIELDS: [&str; 6] = [
    "sqlText",
    "describeOnly",
    "asyncExec",
    "parameters",
    "bindings",
    "bindStage",
];
const IGNORED_QUERY_REQUEST_FIELDS: [&str; 2] = ["sequenceId", "querySubmissionTime"];

#[derive(Deserialize)]
struct QueryRequestBody {
    #[serde(rename = "sqlText")]
    sql_text: String,
    #[serde(rename = "describeOnly", default)]
    describe_only: bool,
    #[serde(rename = "asyncExec", default)]
    async_exec: bool,
    #[serde(default)]
    parameters: Option<HashMap<String, Value>>,
    #[serde(default)]
    bindings: Option<Value>,
    #[serde(rename = "bindStage", default)]
    bind_stage: Option<String>,
}

#[derive(Deserialize)]
struct AbortRequestBody {
    #[serde(rename = "requestId")]
    request_id: String,
}

/// The host exposes typed operations, not an HTTP proxy, so only requests that
/// map onto one are served; any other request is unsupported rather than sent
/// from a sandbox with no outbound network. `abort-request` treats `requestId`
/// as a query id, as the legacy stored-procedure connector does. A
/// `query-request` body field the host has no input for is rejected by name
/// rather than dropped; only client bookkeeping fields are ignored. The
/// `requestId` URL parameter of a `query-request` reaches the host as the
/// request id, so a caller retrying with the same id sends the same id; without
/// one, each call gets a fresh id.
pub(crate) async fn send_http(
    backend: &dyn SnowflakeBackend,
    method: &str,
    path: &str,
    query: Option<&str>,
    body: Option<&[u8]>,
) -> BackendResult<Vec<u8>> {
    match method {
        "GET" => {
            if let Some(query_id) = path.strip_prefix(MONITORING_QUERIES_PREFIX)
                && !query_id.is_empty()
                && !query_id.contains('/')
            {
                return Ok(backend.get_query_status(query_id).await?.into_bytes());
            }
        }
        "POST" if path == QUERY_REQUEST_PATH => {
            let request_id = query_request_id(query)?;
            return Ok(execute_query_request(backend, request_id, body)
                .await?
                .into_bytes());
        }
        "POST" if path == ABORT_REQUEST_PATH => {
            let body: AbortRequestBody =
                serde_json::from_slice(body.unwrap_or_default()).map_err(|error| {
                    BackendError::invalid_argument(format!(
                        "{ABORT_REQUEST_PATH} needs a JSON body with a string `requestId`: {error}"
                    ))
                })?;
            let outcome = backend
                .cancel_query(BackendCancelTarget::QueryId(&body.request_id))
                .await?;
            let response = serde_json::json!({
                "success": outcome == BackendCancelOutcome::Cancelled,
                "code": null,
                "message": null,
                "data": null,
            });
            return Ok(response.to_string().into_bytes());
        }
        _ => {}
    }
    Err(BackendError::unsupported(&format!("{method} {path}")))
}

fn query_request_id(query: Option<&str>) -> BackendResult<uuid::Uuid> {
    let request_id = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "requestId")
        .map(|(_, value)| value);
    match request_id {
        Some(value) => uuid::Uuid::parse_str(&value).map_err(|error| {
            BackendError::invalid_argument(format!(
                "{QUERY_REQUEST_PATH} `requestId` {value:?} is not a UUID: {error}"
            ))
        }),
        None => Ok(uuid::Uuid::new_v4()),
    }
}

async fn execute_query_request(
    backend: &dyn SnowflakeBackend,
    request_id: uuid::Uuid,
    body: Option<&[u8]>,
) -> BackendResult<String> {
    let mut fields: Map<String, Value> =
        serde_json::from_slice(body.unwrap_or_default()).map_err(|error| {
            BackendError::invalid_argument(format!(
                "{QUERY_REQUEST_PATH} needs a JSON object body: {error}"
            ))
        })?;
    fields.retain(|name, value| {
        !value.is_null() && !IGNORED_QUERY_REQUEST_FIELDS.contains(&name.as_str())
    });
    let mut unsupported: Vec<&str> = fields
        .keys()
        .map(String::as_str)
        .filter(|name| !HONORED_QUERY_REQUEST_FIELDS.contains(name))
        .collect();
    if !unsupported.is_empty() {
        unsupported.sort_unstable();
        return Err(BackendError::new(
            error_codes::UNSUPPORTED,
            format!(
                "{QUERY_REQUEST_PATH} body fields {unsupported:?} have no stored-procedure host \
                 equivalent; only {HONORED_QUERY_REQUEST_FIELDS:?} are accepted"
            ),
        ));
    }

    let request: QueryRequestBody =
        serde_json::from_value(Value::Object(fields)).map_err(|error| {
            BackendError::invalid_argument(format!("{QUERY_REQUEST_PATH} body: {error}"))
        })?;
    let bindings = request
        .bindings
        .map(|value| serde_json::value::to_raw_value(&value))
        .transpose()
        .map_err(|error| {
            BackendError::invalid_argument(format!("{QUERY_REQUEST_PATH} `bindings`: {error}"))
        })?;

    let mut input = QueryInput::new(request.sql_text);
    input.describe_only = Some(request.describe_only);
    input.query_parameters = request.parameters;
    input.bind_stage = request.bind_stage;
    input.bindings = bindings.as_deref();
    let options = BackendQueryOptions {
        execution_mode: if request.async_exec {
            QueryExecutionMode::Async
        } else {
            QueryExecutionMode::Blocking
        },
        request_id,
    };
    backend.execute_query_json(&input, options).await
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::config::rest_parameters::{LoginParameters, QueryParameters};
    use crate::rest::snowflake::{LoginResult, QueryInput, query_response};
    use crate::xp_backend::{BackendQueryOptions, error_codes};

    #[derive(Debug, PartialEq)]
    struct RecordedQuery {
        sql: String,
        describe_only: Option<bool>,
        parameters: Option<HashMap<String, Value>>,
        bindings: Option<String>,
        bind_stage: Option<String>,
        async_exec: bool,
        request_id: uuid::Uuid,
    }

    const QUERY_RESPONSE: &str =
        r#"{"success":false,"code":"002003","message":"does not exist","data":{"queryId":"q1"}}"#;

    #[derive(Default)]
    struct RecordingBackend {
        status_ids: Mutex<Vec<String>>,
        cancelled_ids: Mutex<Vec<String>>,
        cancel_outcome: Option<BackendCancelOutcome>,
        queries: Mutex<Vec<RecordedQuery>>,
    }

    #[async_trait]
    impl SnowflakeBackend for RecordingBackend {
        async fn authenticate(
            &self,
            _params: &LoginParameters,
            _session_parameters: Option<&HashMap<String, String>>,
        ) -> BackendResult<LoginResult> {
            unimplemented!()
        }

        async fn execute_query(
            &self,
            _input: &QueryInput<'_>,
            _params: &QueryParameters,
            _options: BackendQueryOptions,
        ) -> BackendResult<query_response::Response> {
            unimplemented!()
        }

        async fn execute_query_json(
            &self,
            input: &QueryInput<'_>,
            options: BackendQueryOptions,
        ) -> BackendResult<String> {
            self.queries.lock().unwrap().push(RecordedQuery {
                sql: input.sql.clone(),
                describe_only: input.describe_only,
                parameters: input.query_parameters.clone(),
                bindings: input.bindings.map(|raw| raw.get().to_owned()),
                bind_stage: input.bind_stage.clone(),
                async_exec: matches!(options.execution_mode, QueryExecutionMode::Async),
                request_id: options.request_id,
            });
            Ok(QUERY_RESPONSE.to_owned())
        }

        async fn get_query_status(&self, query_id: &str) -> BackendResult<String> {
            self.status_ids.lock().unwrap().push(query_id.to_owned());
            Ok(r#"{"success":true,"data":{"queries":[{"sqlText":"SELECT PI()"}]}}"#.to_owned())
        }

        async fn get_query_result(
            &self,
            _query_id: &str,
        ) -> BackendResult<query_response::Response> {
            unimplemented!()
        }

        async fn cancel_query(
            &self,
            target: BackendCancelTarget<'_>,
        ) -> BackendResult<BackendCancelOutcome> {
            let BackendCancelTarget::QueryId(query_id) = target else {
                panic!("expected a query-id cancel, got {target:?}");
            };
            self.cancelled_ids.lock().unwrap().push(query_id.to_owned());
            Ok(self
                .cancel_outcome
                .unwrap_or(BackendCancelOutcome::Cancelled))
        }

        async fn get_session_parameters(&self) -> BackendResult<HashMap<String, String>> {
            unimplemented!()
        }
    }

    const REQUEST_ID: &str = "requestId=0b7c4c7e-8a1d-4f5e-9c3b-2d6a1e4f8b90";

    fn request_id() -> uuid::Uuid {
        uuid::Uuid::parse_str("0b7c4c7e-8a1d-4f5e-9c3b-2d6a1e4f8b90").unwrap()
    }

    fn json(bytes: Vec<u8>) -> serde_json::Value {
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn monitoring_get_returns_the_host_body_verbatim() {
        let backend = RecordingBackend::default();

        let body = send_http(&backend, "GET", "/monitoring/queries/01b2-c3", None, None)
            .await
            .unwrap();

        assert_eq!(
            String::from_utf8(body).unwrap(),
            r#"{"success":true,"data":{"queries":[{"sqlText":"SELECT PI()"}]}}"#
        );
        assert_eq!(*backend.status_ids.lock().unwrap(), ["01b2-c3"]);
    }

    #[tokio::test]
    async fn abort_request_cancels_the_request_id_as_a_query_id() {
        let backend = RecordingBackend::default();

        let body = send_http(
            &backend,
            "POST",
            "/queries/v1/abort-request",
            None,
            Some(br#"{"sqlText":"SELECT PI()","requestId":"01b2-c3"}"#),
        )
        .await
        .unwrap();

        assert_eq!(
            json(body),
            serde_json::json!({"success": true, "code": null, "message": null, "data": null})
        );
        assert_eq!(*backend.cancelled_ids.lock().unwrap(), ["01b2-c3"]);
    }

    #[tokio::test]
    async fn abort_request_reports_failure_when_nothing_was_running() {
        let backend = RecordingBackend {
            cancel_outcome: Some(BackendCancelOutcome::NotRunning),
            ..Default::default()
        };

        let body = send_http(
            &backend,
            "POST",
            "/queries/v1/abort-request",
            None,
            Some(br#"{"requestId":"01b2-c3"}"#),
        )
        .await
        .unwrap();

        assert_eq!(json(body)["success"], serde_json::json!(false));
    }

    #[tokio::test]
    async fn abort_request_without_a_request_id_is_an_invalid_argument() {
        let backend = RecordingBackend::default();

        for body in [None, Some(&b"{}"[..]), Some(&br#"{"requestId":1}"#[..])] {
            let err = send_http(&backend, "POST", "/queries/v1/abort-request", None, body)
                .await
                .unwrap_err();
            assert_eq!(err.code, error_codes::INVALID_ARGUMENT, "body {body:?}");
        }
        assert!(backend.cancelled_ids.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn requests_without_a_host_operation_are_unsupported() {
        let backend = RecordingBackend::default();

        for (method, path) in [
            ("GET", "/monitoring/queries/"),
            ("GET", "/monitoring/queries/q1/result"),
            ("POST", "/monitoring/queries/q1"),
            ("GET", "/queries/v1/abort-request"),
            ("GET", "/queries/q1/result"),
            ("POST", "/session/heartbeat"),
            ("PUT", "/api/v2/databases"),
        ] {
            let err = send_http(&backend, method, path, None, None)
                .await
                .unwrap_err();
            assert_eq!(err.code, error_codes::UNSUPPORTED, "{method} {path}");
            assert_eq!(
                err.message,
                format!("operation `{method} {path}` is not supported by the active backend")
            );
        }
        assert!(backend.status_ids.lock().unwrap().is_empty());
        assert!(backend.cancelled_ids.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn query_request_returns_the_host_body_verbatim() {
        let backend = RecordingBackend::default();

        let body = send_http(
            &backend,
            "POST",
            "/queries/v1/query-request",
            Some(REQUEST_ID),
            Some(br#"{"sqlText":"insert into t select 123","sequenceId":1,"bindings":null}"#),
        )
        .await
        .unwrap();

        assert_eq!(String::from_utf8(body).unwrap(), QUERY_RESPONSE);
        assert_eq!(
            *backend.queries.lock().unwrap(),
            [RecordedQuery {
                sql: "insert into t select 123".into(),
                describe_only: Some(false),
                parameters: None,
                bindings: None,
                bind_stage: None,
                async_exec: false,
                request_id: request_id(),
            }]
        );
    }

    #[tokio::test]
    async fn query_request_forwards_every_honored_field() {
        let backend = RecordingBackend::default();

        send_http(
            &backend,
            "POST",
            "/queries/v1/query-request",
            Some(REQUEST_ID),
            Some(
                br#"{"sqlText":"select ?","describeOnly":true,"asyncExec":true,
                    "parameters":{"QUERY_TAG":"t"},"bindings":{"1":{"type":"FIXED","value":"1"}},
                    "bindStage":"@s/binds","querySubmissionTime":5}"#,
            ),
        )
        .await
        .unwrap();

        assert_eq!(
            *backend.queries.lock().unwrap(),
            [RecordedQuery {
                sql: "select ?".into(),
                describe_only: Some(true),
                parameters: Some(HashMap::from([(
                    "QUERY_TAG".into(),
                    serde_json::json!("t")
                )])),
                bindings: Some(r#"{"1":{"type":"FIXED","value":"1"}}"#.into()),
                bind_stage: Some("@s/binds".into()),
                async_exec: true,
                request_id: request_id(),
            }]
        );
    }

    #[tokio::test]
    async fn query_request_without_a_request_id_gets_a_fresh_one_per_call() {
        let backend = RecordingBackend::default();

        for query in [None, Some("sequenceId=1")] {
            send_http(
                &backend,
                "POST",
                "/queries/v1/query-request",
                query,
                Some(br#"{"sqlText":"select 1"}"#),
            )
            .await
            .unwrap();
        }

        let queries = backend.queries.lock().unwrap();
        assert_eq!(queries.len(), 2);
        assert_ne!(queries[0].request_id, queries[1].request_id);
        assert!(queries.iter().all(|query| !query.request_id.is_nil()));
    }

    #[tokio::test]
    async fn query_request_with_a_non_uuid_request_id_is_an_invalid_argument() {
        let backend = RecordingBackend::default();

        let err = send_http(
            &backend,
            "POST",
            "/queries/v1/query-request",
            Some("requestId=abc"),
            Some(br#"{"sqlText":"select 1"}"#),
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, error_codes::INVALID_ARGUMENT);
        assert!(
            err.message
                .starts_with("/queries/v1/query-request `requestId` \"abc\" is not a UUID: "),
            "{}",
            err.message
        );
        assert!(backend.queries.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn query_request_rejects_fields_the_host_cannot_honor_by_name() {
        let backend = RecordingBackend::default();

        let err = send_http(
            &backend,
            "POST",
            "/queries/v1/query-request",
            None,
            Some(br#"{"sqlText":"select 1","dataframeAst":"x","isInternal":false}"#),
        )
        .await
        .unwrap_err();

        assert_eq!(err.code, error_codes::UNSUPPORTED);
        assert_eq!(
            err.message,
            "/queries/v1/query-request body fields [\"dataframeAst\", \"isInternal\"] have no \
             stored-procedure host equivalent; only [\"sqlText\", \"describeOnly\", \
             \"asyncExec\", \"parameters\", \"bindings\", \"bindStage\"] are accepted"
        );
        assert!(backend.queries.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn query_request_without_a_string_sql_text_is_an_invalid_argument() {
        let backend = RecordingBackend::default();

        for body in [
            None,
            Some(&b"[]"[..]),
            Some(&b"{}"[..]),
            Some(&br#"{"sqlText":1}"#[..]),
            Some(&br#"{"sqlText":"select 1","describeOnly":"yes"}"#[..]),
        ] {
            let err = send_http(&backend, "POST", "/queries/v1/query-request", None, body)
                .await
                .unwrap_err();
            assert_eq!(err.code, error_codes::INVALID_ARGUMENT, "body {body:?}");
        }
        assert!(backend.queries.lock().unwrap().is_empty());
    }
}
