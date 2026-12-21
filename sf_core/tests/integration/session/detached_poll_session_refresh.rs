//! A detached-query poll that returns SessionExpired must refresh the token
//! and retry only the poll, not re-POST the query.
//!
//! Two code paths in `read_response_json` produce `SessionExpired`:
//!   - HTTP 200 with `success:false, code:"390112"` (body-level signal)
//!   - HTTP 401 (status-level signal, no body parsing)
//!
//! The WireMock scenario sequences:
//!   1. POST /queries/v1/query-request → 333334 with getResultUrl (detached)
//!   2. GET  /queries/<id>/result      → SessionExpired (390112 or 401)
//!   3. POST /session/token-request    → 200 with new tokens
//!   4. GET  /queries/<id>/result      → 200 success=true with data
//!
//! A statement can outlive several session tokens. Every poll refreshes its own
//! expired token; a refreshed token rejected on that same poll is not refreshed
//! a second time.

use crate::common::mocks::password;
use crate::common::snowflake_test_client::SnowflakeTestClient;
use crate::common::tls_proxy::MockServerWithTls;
use serde_json::json;
use sf_core::config::param_names;
use std::sync::atomic::{AtomicUsize, Ordering};
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, Respond, ResponseTemplate};

struct DetachedPollHarness {
    mock: MockServerWithTls,
    client: SnowflakeTestClient,
}

impl DetachedPollHarness {
    fn new(
        poll_responder: impl Respond + 'static,
        refresh_responder: impl Respond + 'static,
    ) -> Self {
        let mock = MockServerWithTls::start();
        let client = SnowflakeTestClient::with_int_tests_params(Some(&mock.http_url()));
        client.set_connection_option(param_names::PASSWORD, "test_password"); // pragma: allowlist secret

        mock.mount(password::login_success());
        mock.mount(
            Mock::given(method("POST"))
                .and(path_regex(r"/queries/v1/query-request.*"))
                .respond_with(DetachedQueryResponder),
        );
        mock.mount(
            Mock::given(method("GET"))
                .and(path_regex(r"/queries/detached-test-qid/result.*"))
                .respond_with(poll_responder),
        );
        mock.mount(
            Mock::given(method("POST"))
                .and(path_regex(r"/session/token-request.*"))
                .respond_with(refresh_responder),
        );

        Self { mock, client }
    }

    fn connect_and_query(&self) -> Result<(), String> {
        self.client.connect()?;
        self.client.execute_query_no_unwrap("SELECT 1").map(|_| ())
    }

    fn query_post_count(&self) -> usize {
        self.mock
            .received_requests()
            .into_iter()
            .filter(|r| r.url.path().contains("query-request"))
            .count()
    }

    fn poll_get_count(&self) -> usize {
        self.mock
            .received_requests()
            .into_iter()
            .filter(|r| r.url.path().contains("detached-test-qid/result"))
            .count()
    }

    fn refresh_post_count(&self) -> usize {
        self.mock
            .received_requests()
            .into_iter()
            .filter(|r| r.url.path().contains("token-request"))
            .count()
    }

    fn poll_requests(&self) -> Vec<wiremock::Request> {
        self.mock
            .received_requests()
            .into_iter()
            .filter(|r| r.url.path().contains("detached-test-qid/result"))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Responders
// ---------------------------------------------------------------------------

struct DetachedQueryResponder;

impl Respond for DetachedQueryResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "code": "333334",
            "data": {
                "queryId": "detached-test-qid",
                "getResultUrl": "/queries/detached-test-qid/result",
                "queryResultFormat": "json",
                "rowtype": null,
                "rowset": null,
                "rowsetBase64": null,
                "chunks": null,
                "parameters": []
            }
        }))
    }
}

fn success_poll_body() -> serde_json::Value {
    json!({
        "success": true,
        "data": {
            "queryId": "detached-test-qid",
            "queryResultFormat": "json",
            "rowtype": [{"name": "STATUS", "type": "text", "nullable": true, "length": 16777216, "byteLength": 16777216, "precision": null, "scale": null}],
            "rowset": [["Statement executed successfully."]],
            "total": 1,
            "returned": 1,
            "parameters": [],
            "statementTypeId": 16384
        }
    })
}

fn show_databases_poll_body() -> serde_json::Value {
    json!({
        "success": true,
        "data": {
            "queryId": "detached-test-qid",
            "queryResultFormat": "json",
            "rowtype": [{"name": "name", "type": "text", "nullable": true, "length": 16777216, "byteLength": 16777216, "precision": null, "scale": null}],
            "rowset": [["TEST_DATABASE"]],
            "total": 1,
            "returned": 1,
            "parameters": [],
            "statementTypeId": 4096
        }
    })
}

struct Poll390112ThenSuccess(AtomicUsize);

impl Poll390112ThenSuccess {
    fn new() -> Self {
        Self(AtomicUsize::new(0))
    }
}

impl Respond for Poll390112ThenSuccess {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            ResponseTemplate::new(200).set_body_json(json!({
                "success": false,
                "code": "390112",
                "message": "Your session has expired. Please login again.",
                "data": {}
            }))
        } else {
            ResponseTemplate::new(200).set_body_json(success_poll_body())
        }
    }
}

struct Poll401ThenSuccess(AtomicUsize);

impl Poll401ThenSuccess {
    fn new() -> Self {
        Self(AtomicUsize::new(0))
    }
}

impl Respond for Poll401ThenSuccess {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            ResponseTemplate::new(401)
        } else {
            ResponseTemplate::new(200).set_body_json(success_poll_body())
        }
    }
}

struct RefreshResponder;

impl Respond for RefreshResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "sessionToken": "refreshed-session-token",
                "masterToken": "refreshed-master-token",
                "sessionId": 12345
            }
        }))
    }
}

#[derive(Clone, Copy)]
enum PollStep {
    InProgress,
    Expired390112,
    Expired401,
    Success,
    ShowDatabases,
    ResultNotFound612,
}

struct ScriptedPoll {
    steps: Vec<PollStep>,
    calls: AtomicUsize,
}

impl ScriptedPoll {
    fn new(steps: &[PollStep]) -> Self {
        Self {
            steps: steps.to_vec(),
            calls: AtomicUsize::new(0),
        }
    }
}

impl Respond for ScriptedPoll {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        match self.steps.get(n).copied().unwrap_or(PollStep::Success) {
            PollStep::InProgress => ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "code": "333334",
                "data": {
                    "queryId": "detached-test-qid",
                    "getResultUrl": "/queries/detached-test-qid/result",
                    "rowset": null,
                    "rowsetBase64": null,
                    "chunks": null
                }
            })),
            PollStep::Expired390112 => ResponseTemplate::new(200).set_body_json(json!({
                "success": false,
                "code": "390112",
                "message": "Your session has expired. Please login again.",
                "data": {}
            })),
            PollStep::Expired401 => ResponseTemplate::new(401),
            PollStep::ResultNotFound612 => ResponseTemplate::new(200).set_body_json(json!({
                "success": false,
                "code": "612",
                "message": "Result not found",
                "data": {}
            })),
            PollStep::Success => ResponseTemplate::new(200).set_body_json(success_poll_body()),
            PollStep::ShowDatabases => {
                ResponseTemplate::new(200).set_body_json(show_databases_poll_body())
            }
        }
    }
}

struct RotatingRefreshResponder(AtomicUsize);

impl RotatingRefreshResponder {
    fn new() -> Self {
        Self(AtomicUsize::new(0))
    }
}

impl Respond for RotatingRefreshResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "data": {
                "sessionToken": format!("refreshed-session-token-{n}"),
                "masterToken": format!("refreshed-master-token-{n}"),
                "sessionId": 12345
            }
        }))
    }
}

struct RefreshFailureResponder;

impl Respond for RefreshFailureResponder {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "success": false,
            "code": "390114",
            "message": "Master token expired.",
            "data": null
        }))
    }
}

// ---------------------------------------------------------------------------
// Tests — body-level 390112 triggers refresh
// ---------------------------------------------------------------------------

#[test]
fn poll_390112_retries_only_the_poll_not_the_query_post() {
    let h = DetachedPollHarness::new(Poll390112ThenSuccess::new(), RefreshResponder);

    h.connect_and_query().unwrap();

    assert_eq!(
        h.query_post_count(),
        1,
        "token renewal must retry only the poll, not resubmit the query"
    );
    assert_eq!(
        h.poll_get_count(),
        2,
        "expected 2 GETs (first returns 390112, second succeeds)"
    );
    assert_eq!(h.refresh_post_count(), 1, "expected 1 token refresh");
}

#[test]
fn second_poll_carries_the_refreshed_token() {
    let h = DetachedPollHarness::new(Poll390112ThenSuccess::new(), RefreshResponder);

    h.connect_and_query().unwrap();

    let polls = h.poll_requests();
    assert_eq!(polls.len(), 2, "expected 2 poll GETs");

    let first_auth = polls[0]
        .headers
        .get("authorization")
        .expect("first poll must have Authorization header")
        .to_str()
        .unwrap();
    let second_auth = polls[1]
        .headers
        .get("authorization")
        .expect("second poll must have Authorization header")
        .to_str()
        .unwrap();

    assert!(
        first_auth.contains("mock_session_token"),
        "first poll should carry the original session token, got {first_auth}"
    );
    assert!(
        second_auth.contains("refreshed-session-token"),
        "second poll should carry the refreshed token, got {second_auth}"
    );
}

#[test]
fn refresh_failure_during_poll_does_not_repost_the_query() {
    let h = DetachedPollHarness::new(Poll390112ThenSuccess::new(), RefreshFailureResponder);

    h.client.connect().unwrap();
    let err = h
        .client
        .execute_query_no_unwrap("SELECT 1")
        .expect_err("query should fail when token refresh fails");
    assert!(
        err.contains("390114"),
        "expected master-token terminal error (GS 390114), got: {err}"
    );

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(
        h.poll_get_count(),
        1,
        "only one poll GET before the refresh fails"
    );
}

// ---------------------------------------------------------------------------
// Tests — HTTP 401 triggers refresh (no 390112 in the body)
// ---------------------------------------------------------------------------

#[test]
fn poll_401_retries_only_the_poll_not_the_query_post() {
    let h = DetachedPollHarness::new(Poll401ThenSuccess::new(), RefreshResponder);

    h.connect_and_query().unwrap();

    assert_eq!(
        h.query_post_count(),
        1,
        "token renewal must retry only the poll, not resubmit the query"
    );
    assert_eq!(
        h.poll_get_count(),
        2,
        "expected 2 GETs (first returns 401, second succeeds)"
    );
    assert_eq!(h.refresh_post_count(), 1, "expected 1 token refresh");

    let polls = h.poll_requests();
    let first_auth = polls[0]
        .headers
        .get("authorization")
        .expect("first poll must have Authorization header")
        .to_str()
        .unwrap();
    let second_auth = polls[1]
        .headers
        .get("authorization")
        .expect("second poll must have Authorization header")
        .to_str()
        .unwrap();

    assert!(
        first_auth.contains("mock_session_token"),
        "first poll should carry the original session token, got {first_auth}"
    );
    assert!(
        second_auth.contains("refreshed-session-token"),
        "second poll should carry the refreshed token, got {second_auth}"
    );
}

// ---------------------------------------------------------------------------
// Tests — one refresh per expiry across a long poll
// ---------------------------------------------------------------------------

fn poll_tokens(h: &DetachedPollHarness) -> Vec<String> {
    h.poll_requests()
        .iter()
        .map(|r| {
            r.headers
                .get("authorization")
                .expect("every poll must have an Authorization header")
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn assert_token_per_poll(h: &DetachedPollHarness, expected: &[&str]) {
    let tokens = poll_tokens(h);
    assert_eq!(tokens.len(), expected.len(), "poll count, got {tokens:?}");
    for (index, (actual, wanted)) in tokens.iter().zip(expected).enumerate() {
        assert!(
            actual.contains(wanted),
            "poll {index} should carry {wanted}, got {actual}"
        );
    }
}

#[test]
fn each_expiry_during_one_poll_gets_its_own_refresh() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::InProgress,
            PollStep::Success,
        ]),
        RotatingRefreshResponder::new(),
    );

    h.connect_and_query().unwrap();

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 2, "expected one refresh per expiry");
    assert_token_per_poll(
        &h,
        &[
            "mock_session_token",
            "mock_session_token",
            "refreshed-session-token-1",
            "refreshed-session-token-1",
            "refreshed-session-token-2",
            "refreshed-session-token-2",
        ],
    );
}

#[test]
fn a_run_of_expiries_mixing_body_and_http_signals_is_refreshed_each_time() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[
            PollStep::InProgress,
            PollStep::Expired401,
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::InProgress,
            PollStep::Expired401,
            PollStep::InProgress,
            PollStep::Success,
        ]),
        RotatingRefreshResponder::new(),
    );

    h.connect_and_query().unwrap();

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 3, "expected one refresh per expiry");
    assert_eq!(h.poll_get_count(), 8);
}

#[test]
fn a_refreshed_token_rejected_on_the_same_poll_is_not_refreshed_again() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::Expired390112,
            PollStep::Success,
        ]),
        RotatingRefreshResponder::new(),
    );

    h.client.connect().unwrap();
    let err = h
        .client
        .execute_query_no_unwrap("SELECT 1")
        .expect_err("a token rejected right after its refresh must fail the query");
    assert!(
        err.contains("390112"),
        "expected GS 390112 on the rejected token, got: {err}"
    );

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 1, "expected exactly one refresh");
    assert_eq!(h.poll_get_count(), 3, "no poll after the rejected one");
}

#[test]
fn an_expiry_on_the_first_poll_and_a_later_expiry_are_each_refreshed() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[
            PollStep::Expired390112,
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::Success,
        ]),
        RotatingRefreshResponder::new(),
    );

    h.connect_and_query().unwrap();

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 2, "expected one refresh per expiry");
}

fn two_expiries_script(last: PollStep) -> ScriptedPoll {
    ScriptedPoll::new(&[
        PollStep::InProgress,
        PollStep::Expired390112,
        PollStep::InProgress,
        PollStep::Expired401,
        PollStep::InProgress,
        last,
    ])
}

#[test]
fn each_expiry_during_an_async_execution_poll_gets_its_own_refresh() {
    let h = DetachedPollHarness::new(
        two_expiries_script(PollStep::Success),
        RotatingRefreshResponder::new(),
    );

    h.client.connect().unwrap();
    let stmt = h.client.new_statement();
    h.client.set_statement_async_execution(&stmt, true);
    h.client.set_sql_query(&stmt, "SELECT 1");
    h.client.execute_statement_query(&stmt);

    assert_eq!(h.query_post_count(), 1, "the query must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 2, "expected one refresh per expiry");
    assert_token_per_poll(
        &h,
        &[
            "mock_session_token",
            "mock_session_token",
            "refreshed-session-token-1",
            "refreshed-session-token-1",
            "refreshed-session-token-2",
            "refreshed-session-token-2",
        ],
    );
}

#[test]
fn each_expiry_during_a_get_objects_poll_gets_its_own_refresh() {
    let h = DetachedPollHarness::new(
        two_expiries_script(PollStep::ShowDatabases),
        RotatingRefreshResponder::new(),
    );

    h.client.connect().unwrap();
    h.client.get_catalogs_no_unwrap().unwrap();

    assert_eq!(h.query_post_count(), 1, "the SHOW must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 2, "expected one refresh per expiry");
    assert_eq!(h.poll_get_count(), 6);
}

#[test]
fn a_refreshed_token_rejected_on_the_same_get_objects_poll_is_not_refreshed_again() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[
            PollStep::InProgress,
            PollStep::Expired390112,
            PollStep::Expired390112,
            PollStep::ShowDatabases,
        ]),
        RotatingRefreshResponder::new(),
    );

    h.client.connect().unwrap();
    let err = h
        .client
        .get_catalogs_no_unwrap()
        .expect_err("a token rejected right after its refresh must fail the call");
    assert!(
        err.contains("390112"),
        "expected GS 390112 on the rejected token, got: {err}"
    );

    assert_eq!(h.query_post_count(), 1, "the SHOW must not be re-POSTed");
    assert_eq!(h.refresh_post_count(), 1, "expected exactly one refresh");
    assert_eq!(h.poll_get_count(), 3, "no poll after the rejected one");
}

#[test]
fn refresh_failure_during_a_get_objects_poll_does_not_repost_the_show() {
    let h = DetachedPollHarness::new(Poll390112ThenSuccess::new(), RefreshFailureResponder);

    h.client.connect().unwrap();
    let err = h
        .client
        .get_catalogs_no_unwrap()
        .expect_err("get_objects should fail when token refresh fails");
    assert!(
        err.contains("390114"),
        "expected master-token terminal error (GS 390114), got: {err}"
    );

    assert_eq!(h.query_post_count(), 1, "the SHOW must not be re-POSTed");
    assert_eq!(
        h.poll_get_count(),
        1,
        "only one poll GET before the refresh fails"
    );
}

#[test]
fn an_async_execution_612_on_the_first_poll_is_resubmitted_once_in_sync_mode() {
    let h = DetachedPollHarness::new(
        ScriptedPoll::new(&[PollStep::ResultNotFound612, PollStep::Success]),
        RotatingRefreshResponder::new(),
    );

    h.client.connect().unwrap();
    let stmt = h.client.new_statement();
    h.client.set_statement_async_execution(&stmt, true);
    h.client.set_sql_query(&stmt, "SELECT 1");
    h.client.execute_statement_query(&stmt);

    let async_exec_flags: Vec<bool> = h
        .mock
        .received_requests()
        .into_iter()
        .filter(|r| r.url.path().contains("query-request"))
        .map(|r| {
            serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["asyncExec"]
                .as_bool()
                .unwrap()
        })
        .collect();
    assert_eq!(async_exec_flags, [true, false]);
    assert_eq!(h.poll_get_count(), 2);
    assert_eq!(h.refresh_post_count(), 0);
}
