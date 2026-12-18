//! A driver whose connection is served by an in-process XP backend, for unit
//! tests of the XP stage-transfer and statement paths.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Mutex;

use super::connection::Connection;
use super::global_state::{DatabaseDriverV1, DriverProviders, WrapperPresets};
use crate::config::rest_parameters::{LoginParameters, QueryParameters};
use crate::handle_manager::Handle;
use crate::rest::snowflake::{LoginResult, QueryInput, query_response};
use crate::utils::sync::MutexRecoverExt;
use crate::xp_backend::{
    BackendCancelOutcome, BackendCancelTarget, XpHost, XpHostError, XpHostQueryOptions,
    XpHostResult, error_codes,
};

/// Answers `list_stage_files` with `listing` and `download_stream` with
/// `body`, recording each download source. With `hang_downloads`,
/// `download_stream` never returns. `execute_query` records the SQL it is
/// given and fails, so a test can tell whether a statement reached the host;
/// with `hang_queries` it never returns instead. With `ls_names`, an `ls` is
/// answered with those names instead. With `lists_with_ls` the host has no
/// stage listing, so the driver lists with `ls`. `cancel_query` records the
/// SQL of the request it cancels after `cancel_delay` and reports it
/// cancelled.
pub(super) struct StageBackend {
    pub(super) listing: &'static str,
    pub(super) body: &'static [u8],
    pub(super) hang_downloads: bool,
    pub(super) hang_queries: bool,
    pub(super) ls_names: Option<&'static [&'static str]>,
    pub(super) lists_with_ls: bool,
    pub(super) cancel_delay: Duration,
    pub(super) download_sources: std::sync::Mutex<Vec<String>>,
    pub(super) download_received: tokio::sync::Notify,
    pub(super) queries: std::sync::Mutex<Vec<String>>,
    pub(super) query_received: tokio::sync::Notify,
    pub(super) cancels: std::sync::Mutex<Vec<String>>,
}

impl StageBackend {
    pub(super) fn new(listing: &'static str, body: &'static [u8]) -> Self {
        Self {
            listing,
            body,
            hang_downloads: false,
            hang_queries: false,
            ls_names: None,
            lists_with_ls: false,
            cancel_delay: Duration::ZERO,
            download_sources: std::sync::Mutex::new(Vec::new()),
            download_received: tokio::sync::Notify::new(),
            queries: std::sync::Mutex::new(Vec::new()),
            query_received: tokio::sync::Notify::new(),
            cancels: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub(super) fn download_sources(&self) -> Vec<String> {
        self.download_sources.lock_recover().clone()
    }

    /// The SQL statements the host received through `execute_query`.
    pub(super) fn queries(&self) -> Vec<String> {
        self.queries.lock_recover().clone()
    }

    /// The SQL of each request the host was asked to cancel.
    pub(super) fn cancels(&self) -> Vec<String> {
        self.cancels.lock_recover().clone()
    }
}

#[async_trait]
impl XpHost for StageBackend {
    async fn authenticate(
        &self,
        _params: &LoginParameters,
        _session_parameters: Option<&HashMap<String, String>>,
    ) -> XpHostResult<LoginResult> {
        unimplemented!()
    }

    async fn execute_query(
        &self,
        input: &QueryInput<'_>,
        _params: &QueryParameters,
        _options: XpHostQueryOptions,
    ) -> XpHostResult<query_response::Response> {
        self.queries.lock_recover().push(input.sql.clone());
        self.query_received.notify_one();
        if let Some(names) = self.ls_names
            && input.sql.starts_with("ls ")
        {
            return Ok(ls_response(names));
        }
        if self.hang_queries {
            std::future::pending::<()>().await;
        }
        Err(XpHostError::new(
            error_codes::UNSUPPORTED,
            "execute_query is not served by the stage test backend",
        ))
    }

    async fn get_query_status(&self, _query_id: &str) -> XpHostResult<String> {
        unimplemented!()
    }

    async fn get_query_result(&self, _query_id: &str) -> XpHostResult<query_response::Response> {
        unimplemented!()
    }

    async fn cancel_query(
        &self,
        target: BackendCancelTarget<'_>,
    ) -> XpHostResult<BackendCancelOutcome> {
        let BackendCancelTarget::RequestId { sql_text, .. } = target else {
            unimplemented!()
        };
        tokio::time::sleep(self.cancel_delay).await;
        self.cancels.lock_recover().push(sql_text.to_string());
        Ok(BackendCancelOutcome::Cancelled)
    }

    async fn get_session_parameters(&self) -> XpHostResult<HashMap<String, String>> {
        unimplemented!()
    }

    async fn download_stream(&self, source: &str, _metadata_json: &str) -> XpHostResult<Vec<u8>> {
        self.download_sources
            .lock_recover()
            .push(source.to_string());
        self.download_received.notify_one();
        if self.hang_downloads {
            std::future::pending::<()>().await;
        }
        Ok(self.body.to_vec())
    }

    async fn list_stage_files(
        &self,
        _stage_location: &str,
        _is_exact_match: bool,
    ) -> XpHostResult<String> {
        Ok(self.listing.to_string())
    }

    fn has_stage_listing(&self) -> bool {
        !self.lists_with_ls
    }
}

/// A successful `ls` response listing `names`.
fn ls_response(names: &[&str]) -> query_response::Response {
    let rows: Vec<serde_json::Value> = names
        .iter()
        .map(|name| serde_json::json!([name, "3", "md5", "Thu, 1 Jan 2026 00:00:00 GMT"]))
        .collect();
    let text_column = |name: &str| {
        serde_json::json!({
            "name": name, "type": "text", "length": 1024, "scale": null,
            "precision": null, "nullable": false
        })
    };
    serde_json::from_value(serde_json::json!({
        "data": {
            "rowtype": [
                text_column("name"),
                text_column("size"),
                text_column("md5"),
                text_column("last_modified"),
            ],
            "rowset": rows,
            "total": names.len(),
            "queryId": "01b2c3d4-0000-0000-0000-000000000101",
            "queryResultFormat": "json"
        },
        "code": null,
        "message": null,
        "success": true
    }))
    .expect("ls response")
}

/// A driver with `presets` whose single connection is served by `backend`
/// and has the transport fields a query would need, without a login.
pub(super) fn xp_stage_driver(
    presets: WrapperPresets,
    backend: Arc<impl XpHost + 'static>,
) -> (DatabaseDriverV1, Handle) {
    let driver = DatabaseDriverV1::with_providers(DriverProviders {
        wrapper_presets: presets,
        running_inside_xp: Some(true),
        xp_backend: Some(backend),
        ..Default::default()
    });
    let mut conn = Connection::new();
    conn.xp_slot = Arc::clone(&driver.xp_slot);
    conn.server_url = Some("https://snowflake.com".to_string());
    conn.client_info = Some(crate::config::rest_parameters::test_fixtures::test_client_info());
    conn.http_client = Some(reqwest::Client::new());
    let handle = driver.connections.add_handle(Mutex::new(conn));
    (driver, handle)
}
