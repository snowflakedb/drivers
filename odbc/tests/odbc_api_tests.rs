// extern crate odbc;
// extern crate odbc_sys;
// use odbc::api::*;
// use odbc_sys as sql;

// #[test]
// fn test_alloc_and_free_env_handle() {
//     let mut env_handle: sql::Handle = std::ptr::null_mut();

//     let ret = unsafe {
//         SQLAllocHandle(
//             sql::HandleType::Env,
//             std::ptr::null_mut(),
//             &mut env_handle as *mut sql::Handle,
//         )
//     };

//     assert_eq!(ret, sql::SqlReturn::SUCCESS);
//     assert!(!env_handle.is_null());

//     let ret = unsafe { SQLFreeHandle(sql::HandleType::Env, env_handle) };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);
// }

// #[test]
// #[ignore]
// fn test_connect_and_disconnect() {
//     let mut env_handle: sql::Handle = std::ptr::null_mut();
//     let ret = unsafe {
//         SQLAllocHandle(
//             sql::HandleType::Env,
//             std::ptr::null_mut(),
//             &mut env_handle as *mut sql::Handle,
//         )
//     };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);

//     let mut conn_handle: sql::Handle = std::ptr::null_mut();
//     let ret = unsafe {
//         SQLAllocHandle(
//             sql::HandleType::Dbc,
//             env_handle,
//             &mut conn_handle as *mut sql::Handle,
//         )
//     };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);

//     let server_name = "server_name";
//     let ret = unsafe {
//         SQLConnect(
//             conn_handle,
//             server_name.as_ptr(),
//             server_name.len() as sql::SmallInt,
//             std::ptr::null(),
//             0,
//             std::ptr::null(),
//             0,
//         )
//     };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);

//     let ret = unsafe { SQLDisconnect(conn_handle) };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);

//     let ret = unsafe { SQLFreeHandle(sql::HandleType::Dbc, conn_handle) };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);

//     let ret = unsafe { SQLFreeHandle(sql::HandleType::Env, env_handle) };
//     assert_eq!(ret, sql::SqlReturn::SUCCESS);
// }

use sf_core::{
    config::param_names,
    protobuf::apis::database_driver_v1::{DatabaseDriverClientBlockingExt, database_driver_client},
    protobuf::config_setting_ext::config_option,
    protobuf::generated::database_driver_v1::{
        ConnectionNewRequest, ConnectionSetOptionsRequest, DatabaseInitRequest, DatabaseNewRequest,
    },
};

#[test]
fn smoke_connection_set_tls_config() {
    let client = database_driver_client();
    let db = client
        .database_new_blocking(DatabaseNewRequest {})
        .expect("database_new ok");
    client
        .database_init_blocking(DatabaseInitRequest {
            db_handle: db.db_handle,
        })
        .expect("database_init ok");
    let conn = client
        .connection_new_blocking(ConnectionNewRequest {})
        .unwrap()
        .conn_handle
        .unwrap();

    client
        .connection_set_options_blocking(ConnectionSetOptionsRequest {
            conn_handle: Some(conn),
            options: vec![
                config_option(param_names::VERIFY_HOSTNAME, "true"),
                config_option(param_names::VERIFY_CERTIFICATES, "true"),
                config_option(param_names::CRL_CHECK_MODE, "ENABLED"),
                config_option(param_names::CRL_HTTP_TIMEOUT, 30_i64),
                config_option(param_names::CRL_CONNECTION_TIMEOUT, 10_i64),
                config_option(param_names::MIN_TLS_VERSION, "tls12"),
                config_option(param_names::MAX_TLS_VERSION, "tls13"),
            ]
            .into_iter()
            .collect(),
            no_connection_details: false,
            connections_file_path: None,
        })
        .expect("set options");
}

#[test]
fn c_api_fips_status_reports_without_a_connection() {
    let mut status = sfodbc::c_api::SFFipsStatus { is_fips: u32::MAX };

    assert_eq!(unsafe { sfodbc::c_api::SFGetFipsStatus(&mut status) }, 0);
    assert_eq!(status.is_fips, u32::from(cfg!(feature = "fips")));
}

#[test]
fn c_api_fips_status_rejects_null_output() {
    assert_eq!(
        unsafe { sfodbc::c_api::SFGetFipsStatus(std::ptr::null_mut()) },
        -1
    );
}

#[test]
fn windows_export_list_includes_sf_get_fips_status() {
    let exported = include_str!("../exports.def")
        .lines()
        .any(|line| line.split_whitespace().next() == Some("SFGetFipsStatus"));
    assert!(exported, "SFGetFipsStatus is missing from odbc/exports.def");
}

#[test]
fn c_api_lifecycle_with_telemetry_shim_is_non_fatal() {
    use odbc_sys as sql;
    use sfodbc::c_api::*;

    let mut env: sql::Handle = std::ptr::null_mut();
    let rc = unsafe {
        SQLAllocHandle(
            sql::HandleType::Env,
            std::ptr::null_mut(),
            &mut env as *mut sql::Handle,
        )
    };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLAllocHandle(Env) failed");
    assert!(!env.is_null());

    let mut dbc: sql::Handle = std::ptr::null_mut();
    let rc = unsafe { SQLAllocHandle(sql::HandleType::Dbc, env, &mut dbc as *mut sql::Handle) };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLAllocHandle(Dbc) failed");
    assert!(!dbc.is_null());

    // Statement allocation on a still-Disconnected Dbc exercises the
    // resolver against both the Dbc registry (state == Disconnected) and
    // the Stmt-via-Dbc lookup if allocation happens to succeed. Either way
    // the telemetry shim must not panic, regardless of the SQL return code.
    let mut stmt: sql::Handle = std::ptr::null_mut();
    let alloc_rc =
        unsafe { SQLAllocHandle(sql::HandleType::Stmt, dbc, &mut stmt as *mut sql::Handle) };
    if alloc_rc == sql::SqlReturn::SUCCESS.0 {
        assert!(!stmt.is_null(), "SUCCESS must populate output handle");
        let rc = unsafe { SQLFreeHandle(sql::HandleType::Stmt, stmt) };
        assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLFreeHandle(Stmt) failed");
    } else {
        assert_eq!(
            alloc_rc,
            sql::SqlReturn::ERROR.0,
            "Stmt-on-Disconnected-Dbc must either succeed or return ERROR (not panic / not INVALID_HANDLE)"
        );
    }

    // Tear down in reverse order. Each `SQLFreeHandle` is itself
    // instrumented — once a handle leaves its registry the resolver
    // no-ops on the next call.
    let rc = unsafe { SQLFreeHandle(sql::HandleType::Dbc, dbc) };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLFreeHandle(Dbc) failed");
    let rc = unsafe { SQLFreeHandle(sql::HandleType::Env, env) };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLFreeHandle(Env) failed");

    // After the last env is freed (on Windows, `env_freed` tears down globals;
    // on Unix, globals remain alive), subsequent SQL* calls on invalid handles
    // must still be non-fatal.
    let rc = unsafe { SQLFreeStmt(std::ptr::null_mut(), 0) };
    assert_eq!(
        rc,
        sql::SqlReturn::INVALID_HANDLE.0,
        "SQLFreeStmt on null handle should return INVALID_HANDLE"
    );
}

#[test]
fn telemetry_rpcs_accept_unknown_handles_silently() {
    use sf_core::protobuf::generated::database_driver_v1::{
        ConnectionHandle, TelemetrySendApiUsageRequest, TelemetrySendWrapperErrorRequest,
    };
    let client = database_driver_client();
    let conn = ConnectionHandle {
        id: 0xDEAD,
        magic: 0,
    };

    // Each call is driven through its own `*_blocking` adapter — mirrors
    // how production ODBC telemetry code (`odbc/src/api/telemetry.rs`)
    // dispatches each RPC inside its own `block_on` scope, and avoids
    // composing two large futures into one async block (which overflows
    // the layout query depth for this generated client).
    client
        .telemetry_send_api_usage_blocking(TelemetrySendApiUsageRequest {
            conn_handle: Some(conn),
            api_method: "SQLExecDirect".to_string(),
            passed_arguments: Vec::new(),
        })
        .expect("telemetry_send_api_usage on unknown handle must not error");
    client
        .telemetry_send_wrapper_error_blocking(TelemetrySendWrapperErrorRequest {
            conn_handle: Some(conn),
            exception_type: "ConversionError".to_string(),
            // Wire format must match what `ErrorSource::DataConversion`
            // serialises to via `Display` (snake_case). Hardcoded here
            // because the `api` module isn't publicly re-exported;
            // the round-trip is enforced by the
            // `error_source_wire_format_round_trips` unit test.
            error_source: "data_conversion".to_string(),
        })
        .expect("telemetry_send_wrapper_error on unknown handle must not error");
}

#[test]
fn sql_driver_connect_reports_an_unrecognized_tls_cipher() {
    use odbc_sys as sql;
    use sf_core::utils::sync::MutexRecoverExt;
    use sfodbc::c_api::{SQLAllocHandle, SQLDriverConnect, SQLFreeHandle, SQLGetDiagRec};
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct ResetEnv<'a> {
        _lock: MutexGuard<'a, ()>,
        previous: Option<std::ffi::OsString>,
    }

    impl Drop for ResetEnv<'_> {
        fn drop(&mut self) {
            // SAFETY: `ENV_LOCK` is still held; field drop releases it after this.
            match self.previous.take() {
                Some(value) => unsafe {
                    std::env::set_var(sf_core::env_vars::SNOWFLAKE_TLS_CIPHERS, value);
                },
                None => unsafe { std::env::remove_var(sf_core::env_vars::SNOWFLAKE_TLS_CIPHERS) },
            }
        }
    }

    let lock = ENV_LOCK.lock_recover();
    let previous = std::env::var_os(sf_core::env_vars::SNOWFLAKE_TLS_CIPHERS);
    // SAFETY: `ENV_LOCK` is held for the connect below.
    unsafe {
        std::env::set_var(
            sf_core::env_vars::SNOWFLAKE_TLS_CIPHERS,
            "DHE-RSA-AES256-GCM-SHA384",
        );
    }
    let guard = ResetEnv {
        _lock: lock,
        previous,
    };

    let mut env: sql::Handle = std::ptr::null_mut();
    let rc = unsafe {
        SQLAllocHandle(
            sql::HandleType::Env,
            std::ptr::null_mut(),
            &mut env as *mut sql::Handle,
        )
    };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLAllocHandle(Env) failed");
    let mut dbc: sql::Handle = std::ptr::null_mut();
    let rc = unsafe { SQLAllocHandle(sql::HandleType::Dbc, env, &mut dbc as *mut sql::Handle) };
    assert_eq!(rc, sql::SqlReturn::SUCCESS.0, "SQLAllocHandle(Dbc) failed");

    let conn = b"ACCOUNT=testaccount;USER=testuser;PASSWORD=pw;HOST=127.0.0.1";
    let mut out = [0u8; 8];
    let mut out_len = 0;
    let rc = unsafe {
        SQLDriverConnect(
            dbc,
            std::ptr::null_mut(),
            conn.as_ptr(),
            conn.len() as sql::SmallInt,
            out.as_mut_ptr(),
            out.len() as sql::SmallInt,
            &mut out_len,
            0,
        )
    };
    assert_ne!(rc, sql::SqlReturn::SUCCESS.0, "connect must fail closed");

    let mut state = [0u8; 6];
    let mut native = 0;
    let mut message = [0u8; 1024];
    let mut text_len = 0;
    let diag = unsafe {
        SQLGetDiagRec(
            sql::HandleType::Dbc,
            dbc,
            1,
            state.as_mut_ptr(),
            &mut native,
            message.as_mut_ptr(),
            message.len() as sql::SmallInt,
            &mut text_len,
        )
    };
    assert_eq!(diag, sql::SqlReturn::SUCCESS.0, "SQLGetDiagRec failed");
    let end = message
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(message.len());
    let text = String::from_utf8_lossy(&message[..end]);
    assert!(
        text.contains("SNOWFLAKE_TLS_CIPHERS"),
        "diagnostic should name the variable, got {text}"
    );
    assert!(
        text.contains("DHE-RSA-AES256-GCM-SHA384"),
        "diagnostic should name the rejected suite, got {text}"
    );

    unsafe { SQLFreeHandle(sql::HandleType::Dbc, dbc) };
    unsafe { SQLFreeHandle(sql::HandleType::Env, env) };
    drop(guard);
}

// End-to-end proxy DSN coverage lives in
// `odbc_tests/tests/e2e/session/proxy.cpp`, which exercises the full SQL*
// connect path through a wiremock forward proxy (see Jakub's review on PR
// #1223). The Rust unit tests in `api/connection.rs::tests` cover DSN
// parsing/normalisation; sf_core's `ProxyConfig::from_settings` covers
// the URL-vs-fields merge.
