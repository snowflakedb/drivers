use crate::common::arrow_result_helper::ArrowResultHelper;
use crate::common::mocks::password;
use arrow::array::{Array, AsArray};
use proto_utils::ProtoError;
use serde_json::{Value, json};
use sf_core::config::ParamKey;
use sf_core::config::param_names;
use sf_core::protobuf::apis::database_driver_v1::{
    DatabaseDriverClient, DriverProviders, WrapperPresets, database_driver_client,
    database_driver_client_with,
};
use sf_core::protobuf::generated::database_driver_v1::*;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn connect(server: &MockServer) -> (DatabaseDriverClient, ConnectionHandle, DatabaseHandle) {
    connect_with_options(server, &[]).await
}

pub(super) async fn connect_with_options(
    server: &MockServer,
    overrides: &[(ParamKey, &str)],
) -> (DatabaseDriverClient, ConnectionHandle, DatabaseHandle) {
    password::login_success().mount(server).await;
    connect_to(&server.uri(), overrides).await
}

pub(super) async fn connect_with_presets(
    server: &MockServer,
    overrides: &[(ParamKey, &str)],
    wrapper_presets: WrapperPresets,
) -> (DatabaseDriverClient, ConnectionHandle, DatabaseHandle) {
    password::login_success().mount(server).await;
    let client = database_driver_client_with(DriverProviders {
        wrapper_presets,
        ..Default::default()
    });
    connect_client_to(client, &server.uri(), overrides).await
}

pub(super) async fn connect_to(
    server_url: &str,
    overrides: &[(ParamKey, &str)],
) -> (DatabaseDriverClient, ConnectionHandle, DatabaseHandle) {
    connect_client_to(database_driver_client(), server_url, overrides).await
}

async fn connect_client_to(
    client: DatabaseDriverClient,
    server_url: &str,
    overrides: &[(ParamKey, &str)],
) -> (DatabaseDriverClient, ConnectionHandle, DatabaseHandle) {
    let db = client
        .database_new(DatabaseNewRequest {})
        .await
        .unwrap()
        .db_handle
        .unwrap();
    client
        .database_init(DatabaseInitRequest {
            db_handle: Some(db),
        })
        .await
        .unwrap();
    let conn = client
        .connection_new(ConnectionNewRequest {})
        .await
        .unwrap()
        .conn_handle
        .unwrap();
    client
        .connection_set_options(ConnectionSetOptionsRequest {
            conn_handle: Some(conn),
            options: [
                (param_names::ACCOUNT, "test_account"),
                (param_names::USER, "test_user"),
                (param_names::PASSWORD, "test_password"), // pragma: allowlist secret
                (param_names::HOST, "localhost"),
                (param_names::PROTOCOL, "http"),
                (param_names::SERVER_URL, server_url),
            ]
            .into_iter()
            .map(|(key, value)| {
                (
                    String::from(key),
                    ConfigSetting {
                        value: Some(config_setting::Value::StringValue(value.to_string())),
                    },
                )
            })
            .chain(overrides.iter().map(|(key, value)| {
                (
                    String::from(*key),
                    ConfigSetting {
                        value: Some(config_setting::Value::StringValue(value.to_string())),
                    },
                )
            }))
            .collect(),
            ..Default::default()
        })
        .await
        .unwrap();
    client
        .connection_init(ConnectionInitRequest {
            conn_handle: Some(conn),
            db_handle: Some(db),
            ..Default::default()
        })
        .await
        .unwrap();
    (client, conn, db)
}

async fn mount_show(server: &MockServer, sql: &str, response: Value) {
    Mock::given(method("POST"))
        .and(path("/queries/v1/query-request"))
        .and(body_partial_json(json!({"sqlText": sql})))
        .respond_with(ResponseTemplate::new(200).set_body_json(response))
        .mount(server)
        .await;
}

pub(super) fn show_rows(columns: &[&str], rows: Value) -> Value {
    let rowtype: Vec<_> = columns
        .iter()
        .map(|name| {
            json!({
                "name": name, "type": "text", "nullable": true,
                "length": 16777216, "byteLength": 16777216,
                "precision": null, "scale": null
            })
        })
        .collect();
    json!({
        "success": true,
        "data": {
            "queryId": "mock-show-query",
            "queryResultFormat": "json",
            "rowtype": rowtype,
            "total": rows.as_array().unwrap().len(),
            "rowset": rows
        }
    })
}

async fn get_objects_with_failed_scope(code: &str, sql_state: &str) {
    let server = MockServer::start().await;
    mount_show(
        &server,
        "SHOW DATABASES IN ACCOUNT",
        show_rows(&["name"], json!([["MISSING"], ["SURVIVING"]])),
    )
    .await;
    mount_show(
        &server,
        "SHOW SCHEMAS IN DATABASE \"MISSING\"",
        json!({
            "success": false, "code": code, "message": "SHOW failed",
            "data": {"sqlState": sql_state, "queryId": "failed-show-query"}
        }),
    )
    .await;
    mount_show(
        &server,
        "SHOW SCHEMAS IN DATABASE \"SURVIVING\"",
        show_rows(&["name", "database_name"], json!([["PUBLIC", "SURVIVING"]])),
    )
    .await;
    let (client, conn, db) = connect(&server).await;

    // When one discovered database fails its scoped SHOW beside a database with rows
    let result = client
        .connection_get_objects(ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 2,
            catalog: Some("%".to_string()),
            ..Default::default()
        })
        .await;

    // Then only missing, unauthorized, or unshared scopes are empty; other errors fail
    if code == "001003" {
        let ProtoError::Application(error) = result.unwrap_err() else {
            panic!("expected a server query error");
        };
        assert_eq!(error.vendor_code, Some(1003));
        assert_eq!(error.sql_state.as_deref(), Some("42000"));
    } else {
        let handle = result.unwrap().result_set_handle.unwrap();
        let stream = client
            .result_set_get_stream(ResultSetGetStreamRequest {
                result_set_handle: Some(handle),
            })
            .await
            .unwrap();
        let mut reader = ArrowResultHelper::from_result(stream);
        let batch = reader.next_batch().expect("surviving schema row");
        assert_eq!(batch.num_rows(), 1);
        assert_eq!(batch.column(0).as_string::<i32>().value(0), "SURVIVING");
        let schemas = batch.column(1).as_list::<i64>().value(0);
        let schemas = schemas.as_struct();
        assert_eq!(schemas.len(), 1);
        assert_eq!(schemas.column(0).as_string::<i32>().value(0), "PUBLIC");
        assert!(reader.next_batch().is_none());
        client
            .result_set_release(ResultSetReleaseRequest {
                result_set_handle: Some(handle),
            })
            .await
            .unwrap();
    }
    client
        .connection_release(ConnectionReleaseRequest {
            conn_handle: Some(conn),
        })
        .await
        .unwrap();
    client
        .database_release(DatabaseReleaseRequest {
            db_handle: Some(db),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn get_objects_missing_show_scope_preserves_other_rows_over_wire() {
    for (code, sql_state) in [
        ("002003", "42S02"),
        ("002043", "02000"),
        ("003030", "02000"),
    ] {
        get_objects_with_failed_scope(code, sql_state).await;
    }
}

#[tokio::test]
async fn get_objects_show_syntax_error_fails_over_wire() {
    get_objects_with_failed_scope("001003", "42000").await;
}

#[tokio::test]
async fn metadata_show_keeps_the_final_query_attempt_timeout() {
    let server = MockServer::start().await;
    Mock::given(path("/queries/v1/query-request"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(path("/queries/v1/query-request"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(1250))
                .set_body_json(show_rows(&["name"], json!([["RECOVERED"]]))),
        )
        .mount(&server)
        .await;
    let (client, conn, db) = connect_with_options(
        &server,
        &[
            (param_names::RETRY_WINDOW, "1"),
            (param_names::RETRY_TIMEOUT, "5"),
            (param_names::RETRY_BACKOFF_BASE_MS, "2000"),
            (param_names::RETRY_BACKOFF_JITTER, "none"),
            (param_names::REQUEST_TIMEOUT, "5"),
        ],
    )
    .await;
    let result = client
        .connection_get_objects(ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 1,
            ..Default::default()
        })
        .await
        .expect("an accepted final SHOW must retain its attempt timeout");
    client
        .result_set_release(ResultSetReleaseRequest {
            result_set_handle: result.result_set_handle,
        })
        .await
        .unwrap();
    client
        .connection_release(ConnectionReleaseRequest {
            conn_handle: Some(conn),
        })
        .await
        .unwrap();
    client
        .database_release(DatabaseReleaseRequest {
            db_handle: Some(db),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn metadata_show_preserves_its_outer_request_budget_and_aborts() {
    let server = MockServer::start().await;
    Mock::given(path("/queries/v1/query-request"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_secs(3))
                .set_body_json(show_rows(&["name"], json!([["LATE"]]))),
        )
        .mount(&server)
        .await;
    Mock::given(path("/queries/v1/abort-request"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"success": true})))
        .mount(&server)
        .await;
    let (client, conn, db) = connect_with_options(
        &server,
        &[
            (param_names::REQUEST_TIMEOUT, "1"),
            (param_names::RETRY_TIMEOUT, "5"),
        ],
    )
    .await;
    let result = client
        .connection_get_objects(ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 1,
            ..Default::default()
        })
        .await;
    assert!(
        result.is_err(),
        "the hard metadata request budget must apply"
    );
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|request| request.url.path() == "/queries/v1/abort-request")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a timed-out SHOW must trigger an abort attempt");
    client
        .connection_release(ConnectionReleaseRequest {
            conn_handle: Some(conn),
        })
        .await
        .unwrap();
    client
        .database_release(DatabaseReleaseRequest {
            db_handle: Some(db),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn metadata_show_polling_can_outlive_the_post_request_timeout() {
    let server = MockServer::start().await;
    let running = json!({
        "success": true, "code": "333334",
        "data": {"queryId": "mock-show-query", "getResultUrl": "/queries/mock-show-query/result"}
    });
    Mock::given(method("POST"))
        .and(path("/queries/v1/query-request"))
        .respond_with(ResponseTemplate::new(200).set_body_json(running.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/queries/mock-show-query/result"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(600))
                .set_body_json(running),
        )
        .with_priority(1)
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/queries/mock-show-query/result"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(show_rows(&["name"], json!([["RECOVERED"]]))),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (client, conn, db) =
        connect_with_options(&server, &[(param_names::REQUEST_TIMEOUT, "1")]).await;
    let result = client
        .connection_get_objects(ConnectionGetObjectsRequest {
            conn_handle: Some(conn),
            depth: 1,
            ..Default::default()
        })
        .await
        .expect("polling must keep waiting after the POST's timeout window has elapsed");
    let stream = client
        .result_set_get_stream(ResultSetGetStreamRequest {
            result_set_handle: result.result_set_handle,
        })
        .await
        .unwrap();
    let mut reader = ArrowResultHelper::from_result(stream);
    let batch = reader
        .next_batch()
        .expect("the completed SHOW must return its catalog rows");
    assert_eq!(
        batch.num_rows(),
        1,
        "the SHOW must return the recovered catalog"
    );
    assert_eq!(batch.column(0).as_string::<i32>().value(0), "RECOVERED");
    assert!(
        !server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|request| request.url.path() == "/queries/v1/abort-request"),
        "successful polling must not send an abort when the POST window expires"
    );
    client
        .result_set_release(ResultSetReleaseRequest {
            result_set_handle: result.result_set_handle,
        })
        .await
        .unwrap();
    client
        .connection_release(ConnectionReleaseRequest {
            conn_handle: Some(conn),
        })
        .await
        .unwrap();
    client
        .database_release(DatabaseReleaseRequest {
            db_handle: Some(db),
        })
        .await
        .unwrap();
}
