//! Stage listing for XP-mode PUT/GET. When the host leaves `list_stage_files`
//! null, the driver runs `ls` through the connection's own query path, so the
//! response goes through the driver's reader for every rowset shape. The names
//! are then mapped back onto the stage the user wrote (see
//! [`crate::xp_backend::stage_listing`]).

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::Mutex;

use super::connection::Connection;
use super::error::ApiError;
use super::get_objects::execute_sql_rows;
use super::query_submit::AbortReport;
use crate::rest::snowflake::RestError;
use crate::xp_backend::stage_listing::{
    StageType, describable_stage_name, normalize_stage_path, original_file_name,
    stage_identifier_length, stage_name_length_and_type, url_from_describe_rows,
};
use crate::xp_backend::{StageLister, XpHost, XpHostError, XpHostResult, error_codes};

/// The registered XP backend of a connection, with the stage listing XP-mode
/// PUT and GET use.
#[derive(Clone)]
pub(super) struct XpStageBackend {
    backend: Arc<dyn XpHost>,
    conn: Arc<Mutex<Connection>>,
}

impl XpStageBackend {
    pub(super) fn new(backend: Arc<dyn XpHost>, conn: Arc<Mutex<Connection>>) -> Self {
        Self { backend, conn }
    }

    /// This backend's stage listing. With `report`, each `ls` and `desc stage`
    /// it runs is a request of `report`'s operation; without, each is an
    /// operation of its own.
    pub(super) fn listing<'a>(&'a self, report: Option<&'a AbortReport>) -> XpStageListing<'a> {
        XpStageListing { xp: self, report }
    }
}

/// The stage listing of an [`XpStageBackend`], for one transfer.
pub(super) struct XpStageListing<'a> {
    xp: &'a XpStageBackend,
    report: Option<&'a AbortReport>,
}

impl XpStageListing<'_> {
    pub(super) fn backend(&self) -> &dyn XpHost {
        self.xp.backend.as_ref()
    }

    async fn list_with_ls(
        &self,
        stage_location: &str,
        is_exact_match: bool,
        pattern: Option<&str>,
    ) -> XpHostResult<String> {
        let (name_length, stage_type) = stage_name_length_and_type(stage_location)?;
        let stage_name: String = stage_location.chars().take(name_length).collect();
        let identifier_length =
            stage_identifier_length(&stage_name.chars().skip(1).collect::<String>());

        let rows = execute_sql_rows(
            &self.xp.conn,
            &ls_statement(stage_location, pattern),
            self.report,
        )
        .await
        .map_err(listing_error)?;
        let stage_url = self.external_stage_url(&stage_name, stage_type).await;

        let mut entries = Vec::new();
        for ls_name in rows.iter().filter_map(|row| {
            row.iter()
                .find(|(column, _)| column.eq_ignore_ascii_case("name"))
                .map(|(_, name)| name)
        }) {
            let name = original_file_name(
                ls_name,
                &stage_name,
                identifier_length,
                stage_type,
                stage_url.as_deref(),
            )?;
            if !is_exact_match || name == stage_location {
                entries.push(serde_json::json!({ "name": name }));
            }
        }
        serde_json::to_string(&entries)
            .map_err(|e| XpHostError::protocol(format!("could not encode the stage listing: {e}")))
    }

    /// The URL of an external stage, or `None` for an internal one. A stage
    /// that cannot be described is listed as internal.
    async fn external_stage_url(&self, stage_name: &str, stage_type: StageType) -> Option<String> {
        let described = describable_stage_name(stage_name, stage_type)?;
        // DESC STAGE takes the stage as an identifier, which cannot be bound;
        // `describable_stage_name` only returns a qualified identifier.
        match execute_sql_rows(
            &self.xp.conn,
            &format!("desc stage {described}"),
            self.report,
        )
        .await
        {
            Ok(rows) => url_from_describe_rows(&rows),
            Err(err) => {
                tracing::debug!("desc stage failed, listing the stage as internal: {err}");
                None
            }
        }
    }
}

#[async_trait]
impl StageLister for XpStageListing<'_> {
    async fn list_stage_files(
        &self,
        stage_location: &str,
        is_exact_match: bool,
    ) -> XpHostResult<String> {
        if self.xp.backend.has_stage_listing() {
            return self
                .xp
                .backend
                .list_stage_files(stage_location, is_exact_match)
                .await;
        }
        self.list_with_ls(stage_location, is_exact_match, None)
            .await
    }

    async fn list_stage_files_matching(
        &self,
        stage_location: &str,
        pattern: &str,
    ) -> XpHostResult<String> {
        self.list_with_ls(stage_location, false, Some(pattern))
            .await
    }
}

/// `pattern` goes into the statement as written. It comes from the download's
/// options resolution, which admits exactly one well-formed string literal, so
/// it cannot extend the statement past the `PATTERN` clause.
fn ls_statement(stage_location: &str, pattern: Option<&str>) -> String {
    let path = normalize_stage_path(stage_location);
    match pattern {
        Some(pattern) => format!("ls {path} PATTERN = {pattern}"),
        None => format!("ls {path}"),
    }
}

/// Keeps the error code of a failed `ls`, whether the server reported it or
/// the host's `execute_query` did, so a missing stage reaches the user as a
/// Snowflake error.
fn listing_error(err: ApiError) -> XpHostError {
    let code = match &err {
        ApiError::Query { source, .. } => match source.as_ref() {
            RestError::QueryFailed {
                code: Some(code), ..
            } => Some(*code),
            RestError::Backend { source, .. } => Some(source.code),
            _ => None,
        },
        _ => None,
    };
    XpHostError::new(
        code.unwrap_or(error_codes::PROTOCOL),
        format!("listing the stage failed: {err}"),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::config::rest_parameters::{LoginParameters, QueryParameters};
    use crate::rest::snowflake::{LoginResult, QueryInput, query_response};
    use crate::xp_backend::{BackendCancelOutcome, BackendCancelTarget, XpHostQueryOptions};

    struct UnsupportedListing;

    #[async_trait]
    impl XpHost for UnsupportedListing {
        async fn authenticate(
            &self,
            _params: &LoginParameters,
            _session_parameters: Option<&HashMap<String, String>>,
        ) -> XpHostResult<LoginResult> {
            unimplemented!()
        }

        async fn execute_query(
            &self,
            _input: &QueryInput<'_>,
            _params: &QueryParameters,
            _options: XpHostQueryOptions,
        ) -> XpHostResult<query_response::Response> {
            unimplemented!()
        }

        async fn get_query_status(&self, _query_id: &str) -> XpHostResult<String> {
            unimplemented!()
        }

        async fn get_query_result(
            &self,
            _query_id: &str,
        ) -> XpHostResult<query_response::Response> {
            unimplemented!()
        }

        async fn cancel_query(
            &self,
            _target: BackendCancelTarget<'_>,
        ) -> XpHostResult<BackendCancelOutcome> {
            unimplemented!()
        }

        async fn get_session_parameters(&self) -> XpHostResult<HashMap<String, String>> {
            unimplemented!()
        }

        async fn list_stage_files(
            &self,
            _stage_location: &str,
            _is_exact_match: bool,
        ) -> XpHostResult<String> {
            Err(XpHostError::unsupported("pattern listing"))
        }

        fn has_stage_listing(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_host_listing_error_propagates_without_falling_back_to_ls() {
        let xp = XpStageBackend::new(
            Arc::new(UnsupportedListing),
            Arc::new(Mutex::new(Connection::new())),
        );

        let err = xp
            .listing(None)
            .list_stage_files("@st/dir", false)
            .await
            .expect_err("the host's error must be returned");

        assert_eq!(err, XpHostError::unsupported("pattern listing"));
    }

    #[test]
    fn ls_statement_adds_the_pattern_literal_as_written() {
        assert_eq!(ls_statement("@st/dir", None), "ls '@st/dir'");
        assert_eq!(
            ls_statement("@st/dir", Some(r"'.*a\.csv'")),
            r"ls '@st/dir' PATTERN = '.*a\.csv'"
        );
    }
}
