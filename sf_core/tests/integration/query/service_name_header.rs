use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use serde_json::json;
use sf_core::config::param_names;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, Respond, ResponseTemplate};

#[test]
fn should_send_service_name_header_when_login_returns_service_name() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("my-cluster");
    fixture.mount_query(query_success_response(None));

    // When the client executes a query
    fixture.client.connect().unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 1").unwrap();

    // Then the query request carries X-Snowflake-Service "my-cluster"
    assert_eq!(
        fixture.service_names("query-request"),
        [Some("my-cluster".to_owned())]
    );
}

#[test]
fn should_pick_up_service_name_changed_by_prior_query_response() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "cluster-a"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("cluster-a");

    // And the first query response changes SERVICE_NAME to "cluster-b"
    fixture.mount_query(ServiceNameChangeThenSuccess::new("cluster-b"));

    // When the client executes two queries
    fixture.client.connect().unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 1").unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 2").unwrap();

    // Then the first query request carries X-Snowflake-Service "cluster-a"
    let service_names = fixture.service_names("query-request");
    assert_eq!(service_names[0].as_deref(), Some("cluster-a"));

    // And the second query request carries X-Snowflake-Service "cluster-b"
    assert_eq!(service_names[1].as_deref(), Some("cluster-b"));
}

#[test]
fn should_stop_sending_service_name_header_after_a_query_response_clears_it() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("my-cluster");

    // And the first query response clears SERVICE_NAME
    fixture.mount_query(ServiceNameChangeThenSuccess::new(""));

    // When the client executes two queries
    fixture.client.connect().unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 1").unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 2").unwrap();

    // Then the first query request carries X-Snowflake-Service "my-cluster"
    let service_names = fixture.service_names("query-request");
    assert_eq!(service_names[0].as_deref(), Some("my-cluster"));

    // And the second query request has no X-Snowflake-Service header
    assert_eq!(service_names[1], None);
}

#[test]
fn should_pick_up_service_name_changed_by_a_polled_query_result() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "cluster-a"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("cluster-a");
    fixture.mount_query(DetachedThenSuccess::new());

    // And the first query result poll changes SERVICE_NAME to "cluster-b"
    fixture.mount_result_poll(query_success_response(Some("cluster-b")));

    // When the client executes two queries
    fixture.client.connect().unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 1").unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 2").unwrap();

    // Then the result poll carries X-Snowflake-Service "cluster-a"
    assert_eq!(
        fixture.service_names("qid-1/result"),
        [Some("cluster-a".to_owned())]
    );

    // And the second query request carries X-Snowflake-Service "cluster-b"
    assert_eq!(
        fixture.service_names("query-request")[1].as_deref(),
        Some("cluster-b")
    );
}

#[test]
fn should_send_service_name_header_on_every_request_after_login() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("my-cluster");
    fixture.mount_query(detached_query_response());
    fixture.mock.mount(post_success(
        "/session/token-request",
        json!({
            "sessionToken": "renewed_session_token",
            "masterToken": "renewed_master_token",
            "sessionId": 12345
        }),
    ));
    fixture.mock.mount(post_success("/session", json!({})));
    fixture
        .mock
        .mount(post_success("/telemetry/send", json!({})));

    // And the first result poll reports an expired session
    fixture.mount_result_poll(Poll390112ThenSuccess::new());

    // When the client executes a query and closes the connection
    fixture.client.connect().unwrap();
    fixture.client.execute_query_no_unwrap("SELECT 1").unwrap();
    fixture.client.connection_close_blocking().unwrap();

    // Then the client sends query, result poll, token renewal and logout requests
    let requests = fixture.requests_after_login();
    assert_requested(
        &requests,
        &[
            "/queries/v1/query-request",
            "/queries/qid-1/result",
            "/session/token-request",
            "/session",
        ],
    );

    // And every request after login carries X-Snowflake-Service "my-cluster"
    assert_every_request_carries(&requests, "my-cluster");
}

#[test]
fn should_send_service_name_header_on_async_execution_requests() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    let fixture = ServiceNameFixture::new();
    fixture.mount_login("my-cluster");
    fixture.mount_query(async_submit_response());
    fixture.mock.mount(
        Mock::given(method("GET"))
            .and(path_regex(r"/monitoring/queries/.*"))
            .respond_with(query_status_response()),
    );
    fixture
        .mock
        .mount(post_success("/queries/qid-1/abort-request", json!({})));

    // When the client submits a query asynchronously, gets its status and aborts it
    fixture.client.connect().unwrap();
    let stmt = fixture.client.new_statement();
    fixture.client.set_sql_query(&stmt, "SELECT 1");
    let query_id = fixture.client.execute_statement_async(&stmt);
    fixture.client.get_query_status(&query_id);
    fixture.client.abort_query(&query_id);

    // Then the client sends async query, query status and abort requests
    let requests = fixture.requests_after_login();
    assert_requested(
        &requests,
        &[
            "/queries/v1/query-request",
            "/monitoring/queries/qid-1",
            "/queries/qid-1/abort-request",
        ],
    );

    // And every request after login carries X-Snowflake-Service "my-cluster"
    assert_every_request_carries(&requests, "my-cluster");
}

#[test]
fn should_send_service_name_header_on_the_abort_request_after_a_query_timeout() {
    // Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    let fixture = ServiceNameFixture::new();
    fixture
        .client
        .set_connection_option(param_names::QUERY_TIMEOUT, "1");
    fixture.mount_login("my-cluster");
    fixture
        .mock
        .mount(post_success("/queries/v1/abort-request", json!({})));

    // And the query response arrives after the client-side query timeout
    fixture.mount_query(query_success_response(None).set_delay(Duration::from_secs(5)));

    // When the client executes a query
    fixture.client.connect().unwrap();
    let result = fixture.client.execute_query_no_unwrap("SELECT 1");

    // Then the client sends an abort request for the timed-out query
    assert!(result.is_err(), "a query past QUERY_TIMEOUT must fail");
    let abort = fixture.wait_for_request("/queries/v1/abort-request");
    let abort_body: serde_json::Value = serde_json::from_slice(&abort.body).unwrap();
    assert_eq!(
        abort_body["requestId"].as_str(),
        fixture.query_request_id().as_deref()
    );

    // And the abort request carries X-Snowflake-Service "my-cluster"
    assert_eq!(service_name_header(&abort).as_deref(), Some("my-cluster"));
}

struct ServiceNameFixture {
    mock: MockServerWithTls,
    client: SnowflakeTestClient,
}

impl ServiceNameFixture {
    fn new() -> Self {
        let mock = MockServerWithTls::start();
        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret
        Self { mock, client }
    }

    fn mount_login(&self, service_name: &str) {
        self.mock
            .mount(login_success_with_service_name(service_name));
    }

    fn mount_query(&self, responder: impl Respond + 'static) {
        self.mock.mount(
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/v1/query-request.*"))
                .respond_with(responder),
        );
    }

    fn mount_result_poll(&self, responder: impl Respond + 'static) {
        self.mock.mount(
            Mock::given(method("GET"))
                .and(path_regex(r"/queries/qid-1/result.*"))
                .respond_with(responder),
        );
    }

    fn requests_after_login(&self) -> Vec<wiremock::Request> {
        self.mock
            .received_requests()
            .into_iter()
            .filter(|r| !r.url.path().contains("login-request"))
            .collect()
    }

    fn service_names(&self, path_fragment: &str) -> Vec<Option<String>> {
        self.requests_after_login()
            .iter()
            .filter(|r| r.url.path().contains(path_fragment))
            .map(service_name_header)
            .collect()
    }

    fn query_request_id(&self) -> Option<String> {
        self.requests_after_login()
            .iter()
            .find(|r| r.url.path().contains("query-request"))?
            .url
            .query_pairs()
            .find(|(key, _)| key == "requestId")
            .map(|(_, value)| value.into_owned())
    }

    fn wait_for_request(&self, request_path: &str) -> wiremock::Request {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(request) = self
                .mock
                .received_requests()
                .into_iter()
                .find(|r| r.url.path() == request_path)
            {
                return request;
            }
            assert!(
                Instant::now() < deadline,
                "no {request_path} request within 10s"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn service_name_header(request: &wiremock::Request) -> Option<String> {
    request
        .headers
        .get("X-Snowflake-Service")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn assert_requested(requests: &[wiremock::Request], expected: &[&str]) {
    let paths: BTreeSet<String> = requests
        .iter()
        .map(|r| r.url.path().replace("//", "/"))
        .collect();
    for path in expected {
        assert!(paths.contains(*path), "no {path} request; saw {paths:?}");
    }
}

fn assert_every_request_carries(requests: &[wiremock::Request], service_name: &str) {
    for request in requests {
        assert_eq!(
            service_name_header(request).as_deref(),
            Some(service_name),
            "{} {} has no X-Snowflake-Service header",
            request.method,
            request.url.path()
        );
    }
}

fn login_success_with_service_name(service_name: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path_regex(r"/session/v1/login-request"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "token": "mock_session_token",
                "masterToken": "mock_master_token",
                "sessionId": 12345,
                "validityInSeconds": 3600,
                "masterValidityInSeconds": 14400,
                "parameters": [
                    {
                        "name": "SERVICE_NAME",
                        "value": service_name
                    }
                ],
                "sessionInfo": {
                    "databaseName": "test_database",
                    "schemaName": "test_schema",
                    "warehouseName": "test_warehouse",
                    "roleName": "test_role"
                }
            }
        })))
}

fn query_success_response(new_service_name: Option<&str>) -> ResponseTemplate {
    let parameters = new_service_name.map(|name| {
        json!([{
            "name": "SERVICE_NAME",
            "value": name
        }])
    });

    ResponseTemplate::new(200).set_body_json(json!({
        "success": true,
        "data": {
            "queryId": "qid-1",
            "queryResultFormat": "json",
            "rowset": [],
            "rowtype": [],
            "total": 0,
            "parameters": parameters,
        }
    }))
}

fn detached_query_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true,
        "code": "333334",
        "data": {
            "queryId": "qid-1",
            "getResultUrl": "/queries/qid-1/result",
            "queryResultFormat": "json",
            "parameters": []
        }
    }))
}

fn async_submit_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true,
        "data": {
            "queryId": "qid-1",
            "queryResultFormat": "json",
            "parameters": []
        }
    }))
}

fn query_status_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true,
        "data": {
            "queries": [{
                "status": "RUNNING"
            }]
        }
    }))
}

fn post_success(request_path: &str, data: serde_json::Value) -> Mock {
    Mock::given(method("POST"))
        .and(path(request_path))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": data
        })))
}

struct ServiceNameChangeThenSuccess {
    calls: AtomicUsize,
    new_service_name: String,
}

impl ServiceNameChangeThenSuccess {
    fn new(new_service_name: &str) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            new_service_name: new_service_name.to_owned(),
        }
    }
}

impl Respond for ServiceNameChangeThenSuccess {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            query_success_response(Some(&self.new_service_name))
        } else {
            query_success_response(None)
        }
    }
}

struct DetachedThenSuccess {
    calls: AtomicUsize,
}

impl DetachedThenSuccess {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

impl Respond for DetachedThenSuccess {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            detached_query_response()
        } else {
            query_success_response(None)
        }
    }
}

struct Poll390112ThenSuccess {
    calls: AtomicUsize,
}

impl Poll390112ThenSuccess {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

impl Respond for Poll390112ThenSuccess {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            ResponseTemplate::new(200).set_body_json(json!({
                "success": false,
                "code": "390112",
                "message": "Your session has expired. Please login again.",
                "data": {}
            }))
        } else {
            query_success_response(None)
        }
    }
}
