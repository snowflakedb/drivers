use super::cloud_http::{self, CloudStreamingDownload, CseDownloadInfo, UploadRetryAdapter};
use super::multipart::{self, MultipartConfig, MultipartParams};
use super::types::{
    ByteSource, CloudCredentials, DownloadResponse, EncryptedFileMetadata, EncryptionData,
    LocationType, MaterialDescription, PreparedUpload, StageInfo, StageInfoRefreshError,
    StageInfoRefresher, TransferCtx, UploadStatus, build_encryption_metadata_json,
    percent_encode_path,
};
use super::{RemoteHead, skip_upload_decision};
use crate::config::retry::RetryPolicy;
use crate::governor::{
    AcquireError, AcquireWaitError, Deadline, RequestKind, RequestPermit, TransferOp,
};
use crate::http::retry::{HttpContext, HttpError, execute_with_retry as http_execute_with_retry};
use crate::refresh::{Refresher, execute_with_refresh};
use crate::sensitive::SensitiveString;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_ENGINE};
use bytes::Bytes;
use futures::StreamExt as _;
use futures::TryStreamExt as _;
use reqwest::Method;
use snafu::{IntoError, Location, OptionExt, ResultExt, Snafu};
use std::marker::PhantomData;
use std::time::{Duration, Instant};
use tokio_stream::wrappers::ReceiverStream;

// Azure metadata header names
const AZURE_META_SFC_DIGEST: &str = "x-ms-meta-sfcdigest";
const AZURE_META_ENCRYPTIONDATA: &str = "x-ms-meta-encryptiondata";
const AZURE_META_MATDESC: &str = "x-ms-meta-matdesc";
const AZURE_BLOB_CONTENT_MD5: &str = "x-ms-blob-content-md5";
const CONTENT_MD5: &str = "content-md5";

#[derive(Debug, Clone)]
pub(super) struct AzurePreparedUpload {
    prepared: PreparedUpload,
    blob_content_md5: String,
}

impl AzurePreparedUpload {
    pub(super) fn new(prepared: PreparedUpload, blob_content_md5: String) -> Self {
        Self {
            prepared,
            blob_content_md5,
        }
    }
}

#[cfg(test)]
impl AzurePreparedUpload {
    pub(super) fn upload(&self) -> &PreparedUpload {
        &self.prepared
    }
}

#[cfg(test)]
impl From<PreparedUpload> for AzurePreparedUpload {
    fn from(prepared: PreparedUpload) -> Self {
        let (_, md5) = super::encryption::compute_azure_blob_digests(
            &prepared.source.byte_source(),
            prepared.cse.as_ref().map(|c| &c.encryptor),
        )
        .expect("test fixture blob MD5");
        Self::new(prepared, md5)
    }
}

/// HTTP status code that Azure returns on SAS token expiry or authorization
/// failure. Any 403 triggers a SAS refresh; the body is parsed only for
/// diagnostic logging.
const AZURE_SAS_REFRESH_STATUS: u16 = 403;

/// Known Azure XML error codes that indicate SAS token expiry.
const KNOWN_SAS_EXPIRY_CODES: &[&str] = &["AuthenticationFailed", "InvalidAuthenticationInfo"];

// === SAS-refresh-on-403 infrastructure (mirrors the S3 STS-refresh shape) ===

/// Predicate: does this status code warrant a SAS refresh? Any 403, body-blind.
fn is_expired_sas_error(status_code: u16) -> bool {
    status_code == AZURE_SAS_REFRESH_STATUS
}

/// Extracts `<Code>` from an Azure XML error body. Returns `None` if absent or malformed.
fn parse_azure_error_code(body: &str) -> Option<String> {
    let start = body.find("<Code>")? + "<Code>".len();
    let rel_end = body[start..].find("</Code>")?;
    Some(body[start..start + rel_end].trim().to_string())
}

/// Whether an Azure conditional create correctly lost to an existing blob.
///
/// Azure documents 412 `ConditionNotMet` for failed write conditions, while
/// the blob error table and SDKs also surface 409 `BlobAlreadyExists`.
/// Unknown 409 codes remain errors because they can represent leases,
/// immutability, or other conflicts unrelated to our create-only precondition.
fn is_blob_exists_precondition_error(status_code: u16, body: &str) -> bool {
    let code = parse_azure_error_code(body);
    match status_code {
        412 => code
            .as_deref()
            .is_none_or(|code| matches!(code, "ConditionNotMet" | "BlobAlreadyExists")),
        409 => code.as_deref() == Some("BlobAlreadyExists"),
        _ => false,
    }
}

/// Maps a losing conditional create (412 / `BlobAlreadyExists`) to `Skipped`.
fn skipped_if_blob_exists(
    overwrite: bool,
    status_code: u16,
    body: &str,
    key: &str,
) -> Option<UploadStatus> {
    if !overwrite && is_blob_exists_precondition_error(status_code, body) {
        let code = parse_azure_error_code(body);
        tracing::info!(
            status = status_code,
            code = code.as_deref().unwrap_or("unknown"),
            "Azure conditional upload for {key} found an existing blob; treating as Skipped"
        );
        Some(UploadStatus::Skipped)
    } else {
        None
    }
}

fn log_azure_sas_refresh_failure(err: &AzureUploadError) {
    if let AzureUploadError::StageInfoRefresh { source, .. } = err {
        tracing::error!(reason = %source, "Azure SAS refresh failed; upload aborted");
    }
}

/// Returns a copy of `stage_info` with `creds` replaced.
fn with_creds(stage_info: &StageInfo, creds: CloudCredentials) -> StageInfo {
    let mut info = stage_info.clone();
    info.creds = creds;
    info
}

/// One Azure transfer attempt's error. `SasExpired` is the recoverable 403;
/// everything else is `Other`.
#[derive(Debug)]
enum AzureAttemptError<E> {
    SasExpired {
        status_code: u16,
        body: String,
        url_redacted: String,
        code: Option<String>,
    },
    Other(E),
}

impl<E> AzureAttemptError<E> {
    fn map_other<F, E2>(self, f: F) -> AzureAttemptError<E2>
    where
        F: FnOnce(E) -> E2,
    {
        match self {
            AzureAttemptError::SasExpired {
                status_code,
                body,
                url_redacted,
                code,
            } => AzureAttemptError::SasExpired {
                status_code,
                body,
                url_redacted,
                code,
            },
            AzureAttemptError::Other(e) => AzureAttemptError::Other(f(e)),
        }
    }
}

/// Maps a 403 to the recoverable `SasExpired` (routes to the refresh layer); any
/// other status to `Other`. The single shared home for the 403→refresh decision.
fn map_http_to_attempt<E>(
    status_code: u16,
    body: String,
    url_redacted: &str,
    make_http_err: impl FnOnce(u16, String) -> E,
) -> AzureAttemptError<E> {
    if is_expired_sas_error(status_code) {
        let code = parse_azure_error_code(&body);
        let known_expiry_code = code
            .as_deref()
            .is_some_and(|c| KNOWN_SAS_EXPIRY_CODES.contains(&c));
        tracing::debug!(
            status = status_code,
            code = code.as_deref().unwrap_or("unknown"),
            known_expiry_code,
            url_redacted = %url_redacted,
            "Azure 403; routing to SAS refresh"
        );
        AzureAttemptError::SasExpired {
            status_code,
            body,
            url_redacted: url_redacted.to_string(),
            code,
        }
    } else {
        AzureAttemptError::Other(make_http_err(status_code, body))
    }
}

/// Azure SAS implementation of [`Refresher`]. Forwards to the shared
/// `StageInfoRefresher` coordinator which handles coalescing and single-flight.
struct AzureSasRefresher<'a, E, W> {
    refresher: &'a dyn StageInfoRefresher,
    map_refresh_err: W,
    observed: Instant,
    _marker: PhantomData<fn() -> E>,
}

impl<'a, E, W> AzureSasRefresher<'a, E, W>
where
    W: Fn(StageInfoRefreshError) -> E + Send,
{
    fn new(refresher: &'a dyn StageInfoRefresher, map_refresh_err: W) -> Self {
        Self {
            observed: refresher.cache().cached_at(),
            refresher,
            map_refresh_err,
            _marker: PhantomData,
        }
    }
}

impl<'a, E, W> Refresher<CloudCredentials, AzureAttemptError<E>> for AzureSasRefresher<'a, E, W>
where
    E: Send,
    W: Fn(StageInfoRefreshError) -> E + Send,
{
    fn current(
        &mut self,
    ) -> crate::refresh::RefreshFuture<'_, Result<CloudCredentials, AzureAttemptError<E>>> {
        let creds = self.refresher.cache().snapshot().creds;
        Box::pin(async move { Ok(creds) })
    }

    fn should_refresh(&self, err: &AzureAttemptError<E>) -> bool {
        matches!(err, AzureAttemptError::SasExpired { .. })
    }

    fn refresh(&mut self) -> crate::refresh::RefreshFuture<'_, Result<bool, AzureAttemptError<E>>> {
        Box::pin(async move {
            tracing::info!("Azure hit expired-SAS 403; refreshing stage credentials");
            let new_gen = self
                .refresher
                .refresh(self.observed)
                .await
                .map_err(|e| AzureAttemptError::Other((self.map_refresh_err)(e)))?;
            let advanced = new_gen > self.observed;
            self.observed = new_gen;
            Ok(advanced)
        })
    }
}

/// Runs `attempt` once (no refresher) or in a refresh-retry loop (with
/// refresher), folding `AzureAttemptError<E>` back to `E` at the boundary.
///
/// 403 logging is outcome-tiered: a 403 recovered by a refresh is a `debug!`
/// breadcrumb; a terminal failure logs once — a refresh-mechanism failure at the
/// call site → `error!`, a 403 that survives the refresh → `warn!` here with the
/// status and a SAS-redacted URL.
async fn run_azure_with_sas_refresh<F, Fut, T, E>(
    refresher: Option<&dyn StageInfoRefresher>,
    initial_creds: &CloudCredentials,
    op: &'static str,
    map_refresh_err: impl Fn(StageInfoRefreshError) -> E + Send,
    map_sas_err: impl Fn(u16, String) -> E,
    attempt: F,
) -> Result<T, E>
where
    F: Fn(CloudCredentials) -> Fut,
    Fut: std::future::Future<Output = Result<T, AzureAttemptError<E>>>,
    E: Send,
{
    fn fold_silent<E>(e: AzureAttemptError<E>, map_sas_err: impl Fn(u16, String) -> E) -> E {
        match e {
            AzureAttemptError::Other(inner) => inner,
            AzureAttemptError::SasExpired {
                status_code, body, ..
            } => map_sas_err(status_code, body),
        }
    }

    match refresher {
        Some(r) => {
            let mut sas_refresher = AzureSasRefresher::new(r, map_refresh_err);
            execute_with_refresh(&mut sas_refresher, attempt)
                .await
                .map_err(|e| match e {
                    AzureAttemptError::Other(inner) => inner,
                    AzureAttemptError::SasExpired {
                        status_code,
                        body,
                        url_redacted,
                        code,
                    } => {
                        tracing::warn!(
                            status = status_code,
                            code = code.as_deref().unwrap_or("unknown"),
                            url_redacted = %url_redacted,
                            "Azure {op} failed terminally with 403 after SAS refresh"
                        );
                        map_sas_err(status_code, body)
                    }
                })
        }
        None => attempt(initial_creds.clone())
            .await
            .map_err(|e| fold_silent(e, &map_sas_err)),
    }
}

/// Per-attempt Azure policy: preserves everything the caller configured —
/// backoff, jitter, `max_elapsed`, `max_attempts`, and any user-set extra
/// retryable statuses — and changes exactly one thing: 403 is removed from the
/// retryable set so an expired-SAS 403 fast-fails to the SAS-refresh layer
/// (`run_azure_with_sas_refresh`) instead of being inline-retried. Mirrors the
/// clone-then-mutate shape of `s3_retry_policy` / `gcs_retry_policy` rather than
/// rebuilding from `RetryPolicy::default()` (which silently dropped user config).
fn azure_403_fastfail_policy(base: &RetryPolicy) -> RetryPolicy {
    let mut policy = base.clone();
    policy.extra_retryable_statuses.remove(&403);
    policy
}

/// Applies Azure's atomic create-only precondition when overwrites are
/// forbidden. Both object publication requests (`Put Blob` and
/// `Put Block List`) must pass through this helper so committed-object
/// publication cannot fall back to the HEAD/PUT race.
///
/// This does not isolate uncommitted blocks: deterministic block IDs let
/// concurrent multipart writers replace each other's staged blocks before
/// either commit. That pre-existing residual race is tracked by SNOW-4024287.
fn apply_create_precondition(
    request: reqwest::RequestBuilder,
    overwrite: bool,
) -> reqwest::RequestBuilder {
    if overwrite {
        request
    } else {
        request.header(reqwest::header::IF_NONE_MATCH, "*")
    }
}

/// Runs ONE Azure PUT attempt with in-line retry for non-403 transients.
/// 403 fast-fails as `AzureAttemptError::SasExpired`.
#[allow(clippy::too_many_arguments)]
async fn azure_put_attempt(
    client: &reqwest::Client,
    url: &str,
    sas_token: &str,
    upload: AzurePreparedUpload,
    base: &RetryPolicy,
    overwrite: bool,
    deadline: Deadline,
    _permit: &RequestPermit,
) -> Result<(), AzureAttemptError<AzureUploadError>> {
    let AzurePreparedUpload {
        prepared,
        blob_content_md5,
    } = upload;
    let source = prepared.source.byte_source();
    let digest = prepared.digest;
    let (encryption_metadata, encryptor) = prepared.cse.map(|c| (c.metadata, c.encryptor)).unzip();

    let encryption_data_str = encryption_metadata
        .as_ref()
        .map(|enc_meta| {
            let encryption_data = build_encryption_metadata_json(enc_meta);
            serde_json::to_string(&encryption_data)
        })
        .transpose()
        .context(azure_upload_error::SerializationSnafu)
        .map_err(AzureAttemptError::Other)?;

    let mat_desc_str = encryption_metadata
        .as_ref()
        .map(|enc_meta| serde_json::to_string(&enc_meta.material_desc))
        .transpose()
        .context(azure_upload_error::SerializationSnafu)
        .map_err(AzureAttemptError::Other)?;

    let content_length = match &encryptor {
        Some(enc) => enc.cipher_len(),
        None => match &source {
            ByteSource::Bytes(b) => b.len() as i64,
            ByteSource::Path(p) => tokio::fs::metadata(p)
                .await
                .context(azure_upload_error::SourceIoSnafu)
                .map_err(AzureAttemptError::Other)?
                .len() as i64,
        },
    };

    let full_url = build_sas_url(url, sas_token);
    let policy = azure_403_fastfail_policy(base);
    let url_redacted = url_host_and_path(&full_url);
    let client = client.clone();

    let adapter = AzurePutAttemptRetry {
        url_redacted: url_redacted.clone(),
    };
    cloud_http::upload_with_retry(
        &policy,
        &adapter,
        &reqwest::Method::PUT,
        &url_redacted,
        async move || {
            let body = cloud_http::body_for(&source, encryptor.as_ref())
                .await
                .context(azure_upload_error::SourceIoSnafu)?;

            let mut req = apply_create_precondition(
                client
                    .put(&full_url)
                    .header("x-ms-blob-type", "BlockBlob")
                    .header(AZURE_META_SFC_DIGEST, &digest)
                    .header(CONTENT_MD5, &blob_content_md5)
                    .header(AZURE_BLOB_CONTENT_MD5, &blob_content_md5)
                    .header(reqwest::header::CONTENT_LENGTH, content_length)
                    .body(body),
                overwrite,
            );

            if let Some(ref enc_str) = encryption_data_str {
                req = req.header(AZURE_META_ENCRYPTIONDATA, enc_str);
            }
            if let Some(ref md_str) = mat_desc_str {
                req = req.header(AZURE_META_MATDESC, md_str);
            }
            Ok(req)
        },
        deadline,
        _permit,
    )
    .await?;

    tracing::debug!("Azure blob upload successful");
    Ok(())
}

/// Adapter wiring Azure PUT-attempt errors into [`cloud_http::upload_with_retry`].
/// 403 fast-fails as `AzureAttemptError::SasExpired`.
struct AzurePutAttemptRetry {
    url_redacted: String,
}

impl UploadRetryAdapter for AzurePutAttemptRetry {
    type Err = AzureAttemptError<AzureUploadError>;
    type BuildErr = AzureUploadError;

    fn on_build_err(&self, e: AzureUploadError) -> AzureAttemptError<AzureUploadError> {
        AzureAttemptError::Other(e)
    }

    fn on_http_failure(
        &self,
        status_code: u16,
        body: String,
    ) -> AzureAttemptError<AzureUploadError> {
        map_http_to_attempt(
            status_code,
            sanitize_sas(body),
            &self.url_redacted,
            |status_code, body| AzureUploadError::AzureHttp {
                status_code,
                body,
                location: Location::default(),
            },
        )
    }

    fn on_transport(&self, e: reqwest::Error) -> AzureAttemptError<AzureUploadError> {
        AzureAttemptError::Other(AzureUploadError::Http {
            detail: sanitize_sas(e.to_string()),
            location: Location::default(),
        })
    }

    fn on_exhausted(&self, detail: String) -> AzureAttemptError<AzureUploadError> {
        AzureAttemptError::Other(AzureUploadError::RetryExhausted {
            detail: format!("Azure upload {detail}"),
            location: Location::default(),
        })
    }

    fn on_deadline_exceeded(
        &self,
        elapsed: std::time::Duration,
        budget: std::time::Duration,
    ) -> AzureAttemptError<AzureUploadError> {
        AzureAttemptError::Other(AzureUploadError::DeadlineExceeded {
            elapsed,
            budget,
            location: Location::default(),
        })
    }
}

/// Runs ONE Azure GET attempt with in-line retry for non-403 transients.
/// 403 always fast-fails as `AzureAttemptError::SasExpired`.
///
/// Admission wraps the shared retry loop so the permit covers opening,
/// retries/backoff, terminal classification, and subsequent body ownership.
async fn azure_get_attempt(
    client: &reqwest::Client,
    full_url: &str,
    base: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<reqwest::Response, AzureAttemptError<AzureRequestError>> {
    let send = |remaining_policy: RetryPolicy| async move {
        let http_ctx = HttpContext::new(Method::GET, "azure-transfer");
        let policy = azure_403_fastfail_policy(&remaining_policy);
        let response = http_execute_with_retry(
            || client.get(full_url),
            &http_ctx,
            &policy,
            |r| async move { Ok(r) },
        )
        .await
        .map_err(|e| AzureAttemptError::Other(map_http_error(e)))?;

        if response.status().is_success() {
            return Ok(response);
        }

        let status_code = response.status().as_u16();
        tracing::debug!(
            status = status_code,
            url = %url_host_and_path(full_url),
            "Azure GET attempt returned non-success"
        );
        let body = sanitize_sas(cloud_http::read_error_body(response).await);
        Err(map_http_to_attempt(
            status_code,
            body,
            &url_host_and_path(full_url),
            |status_code, body| AzureRequestError::AzureHttp { status_code, body },
        ))
    };
    cloud_http::run_within_deadline(
        base,
        deadline,
        permit,
        |elapsed, budget| {
            AzureAttemptError::Other(AzureRequestError::DeadlineExceeded { elapsed, budget })
        },
        send,
    )
    .await
}

/// Issues the Azure blob GET under the SAS-refresh-on-403 layer.
/// With a refresher: 403 fast-fails → refresh → retry with new SAS.
/// Without a refresher: run once; 403 surfaces as a terminal error.
async fn azure_get_with_refresh(
    stage_info: &StageInfo,
    filename: &str,
    policy: &RetryPolicy,
    refresher: Option<&dyn StageInfoRefresher>,
    transfer: &TransferOp,
) -> Result<(reqwest::Response, RequestPermit), AzureDownloadError> {
    let client = create_azure_client(stage_info, None).await?;
    let key = format!("{}{filename}", stage_info.key_prefix);
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    let attempt = |creds: CloudCredentials| {
        let stage_info = with_creds(stage_info, creds);
        let key = key.clone();
        let client = client.clone();
        let policy = policy.clone();
        let permit = &permit;
        async move {
            let (url, sas_token) = resolve_url_and_token(&stage_info, &key)
                .map_err(|e| AzureAttemptError::Other(AzureDownloadError::from(e)))?;
            let full_url = build_sas_url(&url, sas_token.reveal());

            azure_get_attempt(&client, &full_url, &policy, deadline, permit)
                .await
                .map_err(|e| e.map_other(AzureDownloadError::from))
        }
    };

    let result = run_azure_with_sas_refresh(
        refresher,
        &stage_info.creds,
        "GET",
        |e| azure_download_error::StageInfoRefreshSnafu.into_error(e),
        |status_code, body| AzureDownloadError::AzureHttp {
            status_code,
            body,
            location: Location::default(),
        },
        attempt,
    )
    .await;

    if let Err(AzureDownloadError::StageInfoRefresh { ref source, .. }) = result {
        tracing::error!(reason = %source, "Azure SAS refresh failed; download aborted");
    }

    Ok((result?, permit))
}

/// Maps an `AzureUploadError` from an in-closure sub-request (HEAD, block PUT,
/// commit) to an attempt error: a 403 becomes the recoverable `SasExpired`
/// (routes to the refresh layer); everything else stays `Other`.
fn sas_expired_or_other(
    e: AzureUploadError,
    url: &str,
    sas_token: &str,
) -> AzureAttemptError<AzureUploadError> {
    match e {
        AzureUploadError::AzureHttp {
            status_code: 403,
            body,
            ..
        } => map_http_to_attempt(
            403,
            body,
            &url_host_and_path(&build_sas_url(url, sas_token)),
            // 403 always maps to SasExpired, so this closure is never invoked.
            |status_code, body| AzureUploadError::AzureHttp {
                status_code,
                body,
                location: Location::default(),
            },
        ),
        // Non-403 (incl. non-HTTP) errors keep their original value + location.
        other => AzureAttemptError::Other(other),
    }
}

enum AzureFileUpload {
    Skipped(UploadStatus),
    Done,
    Multipart {
        creds: CloudCredentials,
        url: String,
    },
}

/// SAS-403 recovery: the pre-upload HEAD and the single-file PUT rotate the SAS
/// and restart the attempt, while multipart self-heals per-block and per-commit
/// (Python-parity per-block resume, SNOW-3406384) — a block 403 retries just
/// that block, keeping already-staged blocks rather than restarting the file.
///
/// Of `tx` this reads the refresher and the request budget; `tx.cleanup` goes
/// unused, because Azure has no abort to register (see `azure_multipart_upload`).
#[cfg(test)]
// One arg over S3/GCS (Azure adds `skip_upload_on_content_match`); a follow-up
// may bundle {multipart, policy, tx} into an opts struct.
#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_to_azure_or_skip(
    prepared: AzurePreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<UploadStatus, AzureUploadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let file_permit = deadline
        .acquire(transfer, RequestKind::WholeObjectPut)
        .await?;
    upload_to_azure_or_skip_admitted(
        prepared,
        stage_info,
        filename,
        overwrite,
        skip_upload_on_content_match,
        multipart,
        policy,
        tx,
        transfer,
        deadline,
        file_permit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_to_azure_or_skip_admitted(
    prepared: AzurePreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<UploadStatus, AzureUploadError> {
    let refresher = tx.refresher;
    let key = format!("{}{filename}", stage_info.key_prefix);
    let head_needed = super::head_needed(overwrite, skip_upload_on_content_match);

    // Build the client once — TLS config is creds-independent; only the SAS in
    // `stage_info.creds` rotates on refresh — and clone it into each attempt.
    let client = create_azure_client(
        stage_info,
        tx.http_client
            .and_then(cloud_http::StorageHttpClient::reqwest),
    )
    .await?;
    // On-cloud byte count (ciphertext length under CSE) decides single-PUT vs
    // multipart; computed once, outside the per-attempt closure.
    let body_len = multipart::upload_body_len(&prepared.prepared)
        .await
        .context(azure_upload_error::SourceIoSnafu)?;

    let attempt = |creds: CloudCredentials| {
        let prepared = prepared.clone();
        let stage_info = with_creds(stage_info, creds.clone());
        let key = key.clone();
        let base = policy.clone();
        let client = client.clone();
        let file_permit = &file_permit;
        async move {
            // One derivation of the SAS from creds — the same helper the block
            // and commit refresh wrappers use — so a creds-variant change lands
            // in a single place.
            let sas_token = azure_sas_from_creds(&stage_info.creds)
                .map_err(AzureAttemptError::Other)?
                .clone();
            let (url, _) = resolve_url_and_token(&stage_info, &key)
                .map_err(|e| AzureAttemptError::Other(AzureUploadError::from(e)))?;
            // 403 fast-fails to the refresh layer for every SAS-bearing request
            // in this attempt (HEAD, single PUT, blocks) — never inline-retried.
            let attempt_policy = azure_403_fastfail_policy(&base);

            // HEAD runs INSIDE the refresh closure so an expired-SAS 403 on the
            // existence/skip probe rotates the SAS and retries, rather than
            // failing closed before the PUT ever runs (mirrors S3/GCS).
            let remote = if head_needed {
                match send_head_to_azure_blob(
                    &client,
                    &url,
                    &sas_token,
                    &attempt_policy,
                    deadline,
                    file_permit,
                )
                .await
                {
                    Ok(remote) => remote,
                    // Expired-SAS 403 on the MANDATORY existence check (!overwrite):
                    // route to refresh + retry rather than failing closed before
                    // the PUT ever runs. This is the bug this change fixes.
                    Err(
                        e @ AzureUploadError::AzureHttp {
                            status_code: 403, ..
                        },
                    ) if !overwrite => {
                        return Err(sas_expired_or_other(e, &url, sas_token.reveal()));
                    }
                    // Any other !overwrite HEAD failure: fail-CLOSED (can't risk
                    // clobbering an existing blob we couldn't verify).
                    Err(e) if !overwrite => return Err(AzureAttemptError::Other(e)),
                    // skip-match only (overwrite=true): fail-OPEN — a missed skip is
                    // just bandwidth; the PUT refreshes on its own 403 if expired.
                    Err(_) => None,
                }
            } else {
                None
            };

            let remote_head = match &remote {
                Some(h) => RemoteHead::Present {
                    digest: h.digest.as_deref(),
                },
                None => RemoteHead::Absent,
            };
            if let Some(status) = skip_upload_decision(
                LocationType::Azure,
                overwrite,
                skip_upload_on_content_match,
                &remote_head,
                &prepared.prepared.digest,
                &key,
            ) {
                return Ok(AzureFileUpload::Skipped(status));
            }

            if multipart.should_chunk(body_len) {
                return Ok(AzureFileUpload::Multipart { creds, url });
            }

            let upload = azure_put_attempt(
                &client,
                &url,
                sas_token.reveal(),
                prepared,
                &base,
                overwrite,
                deadline,
                file_permit,
            )
            .await;

            match upload {
                Ok(()) => Ok(AzureFileUpload::Done),
                Err(AzureAttemptError::Other(AzureUploadError::AzureHttp {
                    status_code,
                    body,
                    location,
                })) => {
                    if let Some(status) =
                        skipped_if_blob_exists(overwrite, status_code, &body, &key)
                    {
                        Ok(AzureFileUpload::Skipped(status))
                    } else {
                        Err(AzureAttemptError::Other(AzureUploadError::AzureHttp {
                            status_code,
                            body,
                            location,
                        }))
                    }
                }
                Err(e) => Err(e),
            }
        }
    };

    let result = run_azure_with_sas_refresh(
        refresher,
        &stage_info.creds,
        "PUT",
        |e| azure_upload_error::StageInfoRefreshSnafu.into_error(e),
        |status_code, body| AzureUploadError::AzureHttp {
            status_code,
            body,
            location: Location::default(),
        },
        attempt,
    )
    .await;

    if let Err(ref err) = result {
        log_azure_sas_refresh_failure(err);
    }

    match result? {
        AzureFileUpload::Skipped(status) => Ok(status),
        AzureFileUpload::Done => Ok(UploadStatus::Uploaded),
        AzureFileUpload::Multipart { creds, url } => {
            drop(file_permit);
            let stage_info = with_creds(stage_info, creds);
            let attempt_policy = azure_403_fastfail_policy(policy);
            let block_ctx = AzureMultipartCtx {
                client: &client,
                url: &url,
                policy: &attempt_policy,
                refresher,
                initial_creds: &stage_info.creds,
                transfer,
                overwrite,
            };
            match azure_multipart_upload(block_ctx, prepared, body_len, multipart).await {
                Ok(()) => Ok(UploadStatus::Uploaded),
                Err(e) => {
                    if let AzureUploadError::AzureHttp {
                        status_code, body, ..
                    } = &e
                        && let Some(status) =
                            skipped_if_blob_exists(overwrite, *status_code, body, &key)
                    {
                        return Ok(status);
                    }
                    log_azure_sas_refresh_failure(&e);
                    Err(e)
                }
            }
        }
    }
}

/// Downloads a file from Azure Blob Storage and returns data with optional encryption metadata.
/// For SSE stages the metadata headers will be absent and `None` is returned.
///
/// On a 403 the `refresher` (if any) fetches a fresh SAS and the GET retries.
pub async fn download_from_azure(
    stage_info: &StageInfo,
    filename: &str,
    policy: &RetryPolicy,
    refresher: Option<&dyn StageInfoRefresher>,
    transfer: &TransferOp,
) -> Result<DownloadResponse, AzureDownloadError> {
    let (response, _permit) =
        azure_get_with_refresh(stage_info, filename, policy, refresher, transfer).await?;

    // Extract metadata from response headers
    let (digest, file_metadata) = parse_azure_file_metadata(response.headers())?;

    let data = response
        .bytes()
        .await
        .map_err(|e| AzureRequestError::Http {
            detail: sanitize_sas(e.to_string()),
        })?
        .to_vec();
    let cloud_byte_count = data.len() as i64;

    Ok(DownloadResponse {
        data,
        digest,
        file_metadata,
        cloud_byte_count,
    })
}

/// Subset of HEAD response metadata consumed by the upload-or-skip path.
/// `None` digest means the header was absent — treat as "cannot compare".
#[derive(Debug, Clone)]
struct RemoteBlobHeader {
    digest: Option<String>,
}

/// Probes the blob with HEAD. Returns:
/// - `Ok(Some(header))` — 200, blob exists (digest captured).
/// - `Ok(None)` — 404, blob absent (safe to upload).
/// - `Err(_)` — any other outcome after retry exhaustion.
async fn send_head_to_azure_blob(
    client: &reqwest::Client,
    url: &str,
    sas_token: &SensitiveString,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<Option<RemoteBlobHeader>, AzureUploadError> {
    let result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| AzureRequestError::DeadlineExceeded { elapsed, budget },
        |remaining_policy| async move {
            azure_request_with_retry(
                || client.head(build_sas_url(url, sas_token.reveal())),
                Method::HEAD,
                &remaining_policy,
            )
            .await
        },
    )
    .await;
    match result {
        Ok(response) => {
            let digest = response
                .headers()
                .get(AZURE_META_SFC_DIGEST)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            Ok(Some(RemoteBlobHeader { digest }))
        }
        Err(AzureRequestError::AzureHttp {
            status_code: 404, ..
        }) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Shared context for every block + commit request in one multipart upload
/// (client, base unsigned `url`, `policy`, and the SAS source: `refresher`, or
/// `initial_creds` when there's none). All borrows → `Copy`, so concurrent block
/// futures share one coordinator; bundled to avoid three `too_many_arguments`.
#[derive(Clone, Copy)]
struct AzureMultipartCtx<'a> {
    client: &'a reqwest::Client,
    url: &'a str,
    policy: &'a RetryPolicy,
    refresher: Option<&'a dyn StageInfoRefresher>,
    initial_creds: &'a CloudCredentials,
    transfer: &'a TransferOp,
    overwrite: bool,
}

/// Uploads `prepared` as an Azure block blob: `Put Block` ×N then `Put Block List`.
/// Per-block SAS-refresh resume: a 403 on one block/commit rotates the SAS
/// (coalesced) and retries just that request; `multipart_ctx.url` is unsigned and signed
/// per attempt from the current creds.
///
/// No abort step, on either the failure or the cancellation path — unlike S3 and
/// GCS, which register one. Azure offers no primitive to abandon an in-progress
/// block-blob upload, and needs none: `Put Block` writes to temporary storage, the
/// blocks never appear in the committed blob, and they are garbage-collected a week
/// after the last `Put Block`. The absence is deliberate;
/// `azure_multipart_upload_registers_no_abort_on_cancel` pins it.
/// <https://learn.microsoft.com/en-us/rest/api/storageservices/put-block>
async fn azure_multipart_upload(
    multipart_ctx: AzureMultipartCtx<'_>,
    upload: AzurePreparedUpload,
    body_len: u64,
    multipart: MultipartParams,
) -> Result<(), AzureUploadError> {
    let AzurePreparedUpload {
        prepared,
        blob_content_md5,
    } = upload;
    let chunk_size = multipart::upload_part_size(
        body_len,
        multipart.upload_part_size,
        &MultipartConfig::AZURE,
    )
    .context(azure_upload_error::FileTooLargeSnafu)?;
    let concurrency = multipart.concurrency;
    // CSE params (cloud metadata + encryptor) are both present or both absent;
    // the metadata + digest ride on the `Put Block List` commit, the encryptor
    // lazily encrypts each block as the part-reader cuts it.
    let source = prepared.source.byte_source();
    let digest = prepared.digest;
    let (encryption_metadata, encryptor) = match prepared.cse {
        Some(c) => (Some(c.metadata), Some(c.encryptor)),
        None => (None, None),
    };
    let (encryption_data_str, mat_desc_str) =
        azure_encryption_header_strs(encryption_metadata.as_ref())?;

    // Blocks read sequentially from the (optionally encrypting) source, staged
    // concurrently. Each block is admitted before it is read so local I/O cannot
    // run ahead of the command budget. Each block signs `url` with the current
    // SAS per attempt and self-heals an expired-SAS 403 (per-block resume).
    let parts_rx = multipart::spawn_admitted_parts(
        source,
        encryptor,
        chunk_size as usize,
        multipart_ctx.transfer.clone(),
        multipart_ctx.policy.max_elapsed,
        RequestKind::PutBlock,
    );

    let mut block_numbers: Vec<i32> = ReceiverStream::new(parts_rx)
        .map(|produced| async move {
            let admitted = produced.map_err(|e| match e {
                multipart::PartProduceError::Io(e) => {
                    azure_upload_error::SourceIoSnafu.into_error(e)
                }
                multipart::PartProduceError::Acquire(source) => AzureUploadError::from(source),
            })?;
            let number = admitted.part.number;
            azure_put_block_with_refresh(
                multipart_ctx,
                admitted.part,
                admitted.deadline,
                admitted.permit,
            )
            .await?;
            Ok::<i32, AzureUploadError>(number)
        })
        .buffer_unordered(concurrency)
        .try_collect()
        .await?;

    // A block blob with zero blocks makes Azure reject `Put Block List` (or
    // commit an empty blob); surface a clear error instead. Unreachable on the
    // normal path (multipart requires `body_len >= threshold >= 1`) — this guards
    // a source truncated to 0 bytes between the size stat and the first read.
    // Mirrors the S3 empty-parts guard in `s3_transfer.rs`.
    if block_numbers.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "no blocks produced (source became empty before read)",
        ))
        .context(azure_upload_error::SourceIoSnafu);
    }

    // `Put Block List` must name the blocks in blob order; uploads finished out
    // of order, so sort by the original part number.
    block_numbers.sort_unstable();

    azure_put_block_list_with_refresh(
        multipart_ctx,
        &block_numbers,
        &digest,
        &blob_content_md5,
        encryption_data_str.as_deref(),
        mat_desc_str.as_deref(),
    )
    .await?;

    tracing::debug!(
        "Azure block-blob upload committed ({} blocks)",
        block_numbers.len()
    );
    Ok(())
}

/// Fixed-width, base64 block id for a 1-based part number. Azure requires every
/// block id in an upload to be the same length; eight digits covers the 50 000
/// block ceiling with room to spare.
///
/// TODO(SNOW-4024287): include a fixed-width per-upload nonce. IDs derived
/// only from part number collide across concurrent writers to the same blob,
/// allowing one writer's staged blocks to replace another's before conditional
/// commit.
fn azure_block_id(number: i32) -> String {
    BASE64_ENGINE.encode(format!("block{number:08}"))
}

/// Stages one block via `Put Block` (no metadata; that rides on the commit).
async fn azure_put_block(
    client: &reqwest::Client,
    full_url: &str,
    part: multipart::UploadPart,
    policy: &RetryPolicy,
    deadline: Deadline,
    _permit: &RequestPermit,
) -> Result<(), AzureUploadError> {
    let block_id = azure_block_id(part.number);
    let body = part.body;
    let content_length = body.len();
    let client = client.clone();
    let url_owned = full_url.to_string();
    azure_upload_with_retry(
        async move || {
            Ok(client
                .put(&url_owned)
                .query(&[("comp", "block"), ("blockid", block_id.as_str())])
                .header(reqwest::header::CONTENT_LENGTH, content_length)
                .body(reqwest::Body::from(body.clone())))
        },
        &Method::PUT,
        full_url,
        policy,
        deadline,
        _permit,
    )
    .await
}

/// Extracts the Azure SAS token from `creds`, or `MissingAzureCredentials` if
/// they aren't Azure. The single home for the "which credential variant carries
/// the SAS" check, shared by the single-PUT/HEAD attempt and the per-block and
/// commit refresh wrappers.
fn azure_sas_from_creds(creds: &CloudCredentials) -> Result<&SensitiveString, AzureUploadError> {
    match creds {
        CloudCredentials::Azure { sas_token } => Ok(sas_token),
        _ => Err(AzureUploadError::MissingAzureCredentials {
            location: Location::default(),
        }),
    }
}

/// Stages one block under the SAS-refresh layer: signs `multipart_ctx.url` per attempt and
/// on a 403 rotates the SAS (coalesced) and retries *this block only*. No
/// refresher → the block runs once and a 403 is terminal.
async fn azure_put_block_with_refresh(
    multipart_ctx: AzureMultipartCtx<'_>,
    part: multipart::UploadPart,
    deadline: Deadline,
    permit: RequestPermit,
) -> Result<(), AzureUploadError> {
    let number = part.number;
    let body = part.body;
    run_azure_with_sas_refresh(
        multipart_ctx.refresher,
        multipart_ctx.initial_creds,
        "PUT block",
        |e| azure_upload_error::StageInfoRefreshSnafu.into_error(e),
        |status_code, body| AzureUploadError::AzureHttp {
            status_code,
            body,
            location: Location::default(),
        },
        |creds| {
            let client = multipart_ctx.client.clone();
            let policy = multipart_ctx.policy.clone();
            let url = multipart_ctx.url.to_string();
            let body = body.clone();
            let permit = &permit;
            async move {
                let sas = azure_sas_from_creds(&creds).map_err(AzureAttemptError::Other)?;
                let full_url = build_sas_url(&url, sas.reveal());
                azure_put_block(
                    &client,
                    &full_url,
                    multipart::UploadPart { number, body },
                    &policy,
                    deadline,
                    permit,
                )
                .await
                .map_err(|e| sas_expired_or_other(e, &url, sas.reveal()))
            }
        },
    )
    .await
}

/// Commits via `Put Block List` under the SAS-refresh layer: a 403 rotates the
/// SAS and retries the commit (staged blocks untouched — Azure keeps them). No
/// refresher → terminal 403.
///
/// Commit-403 recovery holds only when no earlier block refreshed the SAS. Once
/// a block refresh arms the coordinator's 10-min coalesce window, a commit 403
/// coalesces to that just-fetched generation and terminates without a re-fetch —
/// the window is intentionally not bypassed, since re-stamping `cached_at` for
/// the same rejected SAS would spin a GS-refresh loop. This matches the old
/// whole-file restart, which would also re-stage under the same coalesced creds.
async fn azure_put_block_list_with_refresh(
    multipart_ctx: AzureMultipartCtx<'_>,
    block_numbers: &[i32],
    digest: &str,
    blob_content_md5: &str,
    encryption_data_str: Option<&str>,
    mat_desc_str: Option<&str>,
) -> Result<(), AzureUploadError> {
    let deadline = Deadline::from_budget(multipart_ctx.policy.max_elapsed);
    let permit = deadline
        .acquire(multipart_ctx.transfer, RequestKind::PutBlockList)
        .await?;
    run_azure_with_sas_refresh(
        multipart_ctx.refresher,
        multipart_ctx.initial_creds,
        "PUT block list",
        |e| azure_upload_error::StageInfoRefreshSnafu.into_error(e),
        |status_code, body| AzureUploadError::AzureHttp {
            status_code,
            body,
            location: Location::default(),
        },
        |creds| {
            let client = multipart_ctx.client.clone();
            let policy = multipart_ctx.policy.clone();
            let url = multipart_ctx.url.to_string();
            let block_numbers = block_numbers.to_vec();
            let digest = digest.to_string();
            let blob_content_md5 = blob_content_md5.to_string();
            let encryption_data_str = encryption_data_str.map(str::to_string);
            let mat_desc_str = mat_desc_str.map(str::to_string);
            let permit = &permit;
            async move {
                let sas = azure_sas_from_creds(&creds).map_err(AzureAttemptError::Other)?;
                let full_url = build_sas_url(&url, sas.reveal());
                azure_put_block_list(
                    &client,
                    &full_url,
                    AzureBlockListCommit {
                        block_numbers: &block_numbers,
                        digest: &digest,
                        blob_content_md5: &blob_content_md5,
                        encryption_data: encryption_data_str.as_deref(),
                        material_description: mat_desc_str.as_deref(),
                        overwrite: multipart_ctx.overwrite,
                    },
                    &policy,
                    deadline,
                    permit,
                )
                .await
                .map_err(|e| sas_expired_or_other(e, &url, sas.reveal()))
            }
        },
    )
    .await
}

/// Inputs that define the atomic `Put Block List` publication request.
///
/// Azure does not expose staged blocks until this commit succeeds, so the
/// overwrite policy belongs here alongside the ordered block IDs and object
/// metadata.
struct AzureBlockListCommit<'a> {
    block_numbers: &'a [i32],
    digest: &'a str,
    blob_content_md5: &'a str,
    encryption_data: Option<&'a str>,
    material_description: Option<&'a str>,
    overwrite: bool,
}

impl AzureBlockListCommit<'_> {
    /// Serializes the ordered block IDs as Azure's `Put Block List` XML body,
    /// naming every block as `<Latest>` so an uncommitted block wins over any
    /// committed block sharing its id. That preference is also what lets two
    /// concurrent writers commit a mixed blob today (SNOW-4024287): with block
    /// ids derived from the part number alone, "latest" can mean the other
    /// writer's block.
    fn body(&self) -> String {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<BlockList>");
        for &number in self.block_numbers {
            xml.push_str("<Latest>");
            xml.push_str(&azure_block_id(number));
            xml.push_str("</Latest>");
        }
        xml.push_str("</BlockList>");
        xml
    }
}

/// Commits the staged blocks with `Put Block List`, attaching the digest and
/// (for CSE) encryption metadata headers.
async fn azure_put_block_list(
    client: &reqwest::Client,
    full_url: &str,
    commit: AzureBlockListCommit<'_>,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<(), AzureUploadError> {
    let body = commit.body();
    let client = client.clone();
    let url_owned = full_url.to_string();
    let digest = commit.digest.to_string();
    let blob_content_md5 = commit.blob_content_md5.to_string();
    let encryption_data_str = commit.encryption_data.map(str::to_string);
    let mat_desc_str = commit.material_description.map(str::to_string);
    let overwrite = commit.overwrite;
    azure_upload_with_retry(
        async move || {
            let mut req = apply_create_precondition(
                client
                    .put(&url_owned)
                    .query(&[("comp", "blocklist")])
                    .header(AZURE_META_SFC_DIGEST, &digest)
                    .header(AZURE_BLOB_CONTENT_MD5, &blob_content_md5)
                    .body(body.clone()),
                overwrite,
            );

            if let Some(enc) = &encryption_data_str {
                req = req.header(AZURE_META_ENCRYPTIONDATA, enc);
            }
            if let Some(md) = &mat_desc_str {
                req = req.header(AZURE_META_MATDESC, md);
            }
            Ok(req)
        },
        &Method::PUT,
        full_url,
        policy,
        deadline,
        permit,
    )
    .await
}

/// Serializes the CSE encryption-data and material-description metadata header
/// values from the (optional) CSE metadata (both `None` for SSE). Shared by the
/// single `Put Blob` and the multipart `Put Block List` paths.
fn azure_encryption_header_strs(
    encryption_metadata: Option<&EncryptedFileMetadata>,
) -> Result<(Option<String>, Option<String>), AzureUploadError> {
    let encryption_data_str = encryption_metadata
        .map(|enc_meta| serde_json::to_string(&build_encryption_metadata_json(enc_meta)))
        .transpose()
        .context(azure_upload_error::SerializationSnafu)?;
    let mat_desc_str = encryption_metadata
        .map(|enc_meta| serde_json::to_string(&enc_meta.material_desc))
        .transpose()
        .context(azure_upload_error::SerializationSnafu)?;
    Ok((encryption_data_str, mat_desc_str))
}

// --- Retry logic (delegates to http::retry) ---

/// Executes an Azure HTTP request with in-line retry for non-403 transients.
/// Its HEAD/ranged-GET callers pass `azure_403_fastfail_policy`, so a 403 fast-fails
/// out to the SAS-refresh layer (`run_azure_with_sas_refresh`) instead of retrying.
///
/// This low-level helper is admission-agnostic; transfer callers wrap it in a
/// scoped admission seam so the shared GS-capable retry loop is not gated.
async fn azure_request_with_retry<F>(
    build_request: F,
    method: Method,
    policy: &RetryPolicy,
) -> Result<reqwest::Response, AzureRequestError>
where
    F: Fn() -> reqwest::RequestBuilder,
{
    let http_ctx = HttpContext::new(method, "azure-transfer");

    let response =
        http_execute_with_retry(build_request, &http_ctx, policy, |r| async move { Ok(r) })
            .await
            .map_err(map_http_error)?;

    tracing::debug!(status = response.status().as_u16(), "HTTP response");

    if response.status().is_success() {
        return Ok(response);
    }

    let status_code = response.status().as_u16();
    // Scrub SAS signatures from the URL that Azure error bodies often echo.
    // TODO(SNOW-3406377): centralise SAS redaction instead of per-call-site scrubbing.
    let body = sanitize_sas(cloud_http::read_error_body(response).await);
    Err(AzureRequestError::AzureHttp { status_code, body })
}

/// Adapter that wires `AzureUploadError` variants into the shared
/// [`cloud_http::upload_with_retry`] loop. Azure has no special-status hook
/// (unlike GCS' 401), but it does run `sanitize_sas` on every transport-error
/// string before surfacing it.
struct AzureUploadRetry;

impl UploadRetryAdapter for AzureUploadRetry {
    type Err = AzureUploadError;
    type BuildErr = AzureUploadError;

    fn on_build_err(&self, e: AzureUploadError) -> AzureUploadError {
        e
    }

    fn on_http_failure(&self, status_code: u16, body: String) -> AzureUploadError {
        // Azure error bodies often echo the request URL, so scrub SAS signatures
        // before stuffing the body into the user-facing error variant.
        azure_upload_error::AzureHttpSnafu {
            status_code,
            body: sanitize_sas(body),
        }
        .build()
    }

    fn on_transport(&self, e: reqwest::Error) -> AzureUploadError {
        azure_upload_error::HttpSnafu {
            detail: sanitize_sas(e.to_string()),
        }
        .build()
    }

    fn on_exhausted(&self, detail: String) -> AzureUploadError {
        azure_upload_error::RetryExhaustedSnafu {
            detail: format!("Azure upload {detail}"),
        }
        .build()
    }

    fn on_deadline_exceeded(
        &self,
        elapsed: std::time::Duration,
        budget: std::time::Duration,
    ) -> AzureUploadError {
        azure_upload_error::DeadlineExceededSnafu { elapsed, budget }.build()
    }
}

/// Executes an Azure upload with retry, accepting a **fallible** request-builder closure.
///
/// Unlike `azure_request_with_retry`, the closure may return `Err(AzureUploadError)`
/// (e.g. if the source file cannot be opened on a retry attempt). A build failure
/// is treated as non-retryable and propagated immediately.
///
/// Takes the injected `&RetryPolicy` (not a bare `max_attempts`) for the same
/// reason as `azure_request_with_retry`: tests can supply zero backoff.
async fn azure_upload_with_retry<F>(
    build_request: F,
    method: &reqwest::Method,
    url: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<(), AzureUploadError>
where
    F: AsyncFn() -> Result<reqwest::RequestBuilder, AzureUploadError>,
{
    cloud_http::upload_with_retry(
        policy,
        &AzureUploadRetry,
        method,
        url,
        build_request,
        deadline,
        permit,
    )
    .await
}

fn map_http_error(e: HttpError) -> AzureRequestError {
    match e {
        HttpError::Transport { source, .. } => AzureRequestError::Http {
            detail: sanitize_sas(source.to_string()),
        },
        HttpError::DeadlineExceeded {
            configured,
            elapsed,
            ..
        }
        | HttpError::TransportDeadlineExceeded {
            configured,
            elapsed,
            ..
        }
        | HttpError::BodyReadDeadlineExceeded {
            configured,
            elapsed,
            ..
        } => AzureRequestError::DeadlineExceeded {
            elapsed,
            budget: configured,
        },
        other => AzureRequestError::RetryExhausted {
            detail: sanitize_sas(other.to_string()),
        },
    }
}

// --- Helpers ---

async fn create_azure_client(
    stage_info: &StageInfo,
    shared: Option<&reqwest::Client>,
) -> Result<reqwest::Client, AzureRequestError> {
    match shared {
        Some(client) => Ok(client.clone()),
        None => cloud_http::build_azure_gcs_client(&stage_info.transport)
            .await
            .map_err(|e| {
                HttpSnafu {
                    detail: e.to_string(),
                }
                .build()
            }),
    }
}

/// Constructs the Azure Blob Storage URL and extracts the SAS token from stage info.
///
/// URL format: `https://{storageAccount}.{blob_endpoint}/{container}/{blob_path}`
///
/// The endpoint value comes from Snowflake and may vary by environment
/// (commercial, government, China). It is used as-is from the server response,
/// with a `blob.` prefix prepended only if absent.
fn resolve_url_and_token<'a>(
    stage_info: &'a StageInfo,
    key: &str,
) -> Result<(String, &'a SensitiveString), AzureRequestError> {
    let sas_token = match &stage_info.creds {
        CloudCredentials::Azure { sas_token } => sas_token,
        _ => return Err(AzureRequestError::MissingAzureCredentials),
    };

    let url = build_azure_url(stage_info, key)?;
    Ok((url, sas_token))
}

/// Builds the Azure Blob Storage URL for a given object key.
///
/// When `endpoint` contains a URL scheme (`http://` or `https://`), it is used directly
/// as the base URL. This supports Azure-compatible local emulators (e.g. Azurite) and
/// testing with mock servers. Otherwise, the standard Azure URL pattern
/// `https://{storageAccount}.blob.{endpoint}/{container}/{key}` is used.
fn build_azure_url(stage_info: &StageInfo, key: &str) -> Result<String, AzureRequestError> {
    let encoded_key = percent_encode_path(key);

    // If endpoint contains a scheme, use it directly (e.g. Azurite or test servers).
    if let Some(ref ep) = stage_info.endpoint
        && (ep.starts_with("http://") || ep.starts_with("https://"))
    {
        return Ok(format!("{ep}/{}/{encoded_key}", stage_info.bucket));
    }

    // Standard Azure URL: https://{account}.blob.{endpoint}/{bucket}/{key}
    let storage_account = stage_info
        .storage_account
        .as_ref()
        .filter(|sa| !sa.is_empty())
        .ok_or(AzureRequestError::MissingMetadata {
            field: "storage_account".to_string(),
        })?;

    let raw_endpoint = stage_info
        .endpoint
        .as_deref()
        .unwrap_or("blob.core.windows.net");

    // Normalize the endpoint to a bare hostname (strip any URL scheme or path).
    let endpoint = {
        let without_scheme = raw_endpoint
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(raw_endpoint);
        without_scheme
            .trim_start_matches('/')
            .split('/')
            .next()
            .unwrap_or(without_scheme)
    };

    // The Snowflake server may provide the endpoint with or without the "blob." prefix.
    // Azure Government uses "blob.core.usgovcloudapi.net", Azure China uses
    // "blob.core.chinacloudapi.cn". We prepend "blob." only when it's missing.
    let blob_endpoint = if endpoint.starts_with("blob.") {
        endpoint.to_string()
    } else {
        format!("blob.{endpoint}")
    };

    Ok(format!(
        "https://{storage_account}.{blob_endpoint}/{}/{encoded_key}",
        stage_info.bucket
    ))
}

/// Appends the SAS token to a URL as a query parameter.
fn build_sas_url(base_url: &str, sas_token: &str) -> String {
    let token = sas_token.strip_prefix('?').unwrap_or(sas_token);
    let separator = if base_url.contains('?') { "&" } else { "?" };
    format!("{base_url}{separator}{token}")
}

fn try_get_header(
    headers: &reqwest::header::HeaderMap,
    name: &str,
) -> Result<Option<String>, AzureDownloadError> {
    match headers.get(name) {
        Some(value) => {
            let s = value
                .to_str()
                .context(azure_download_error::InvalidHeaderValueSnafu)?;
            Ok(Some(s.to_string()))
        }
        None => Ok(None),
    }
}

/// Parses the `sfcdigest` and (for CSE) the `encryptiondata` / `matdesc`
/// metadata headers from an Azure response. All metadata is absent for SSE
/// stages; when `encryptiondata` is present, `matdesc` must be too. Shared by
/// every Azure download path (buffered, streaming, ranged).
fn parse_azure_file_metadata(
    headers: &reqwest::header::HeaderMap,
) -> Result<(Option<String>, Option<EncryptedFileMetadata>), AzureDownloadError> {
    let digest = try_get_header(headers, AZURE_META_SFC_DIGEST)?;

    let file_metadata = match try_get_header(headers, AZURE_META_ENCRYPTIONDATA)? {
        Some(encryption_data_str) => {
            let enc_data: EncryptionData = serde_json::from_str(&encryption_data_str)
                .context(azure_download_error::DeserializationSnafu)?;
            let mat_desc_str = try_get_header(headers, AZURE_META_MATDESC)?.context(
                azure_download_error::MissingMetadataSnafu {
                    field: AZURE_META_MATDESC,
                },
            )?;
            let material_desc: MaterialDescription = serde_json::from_str(&mat_desc_str)
                .context(azure_download_error::DeserializationSnafu)?;
            Some(EncryptedFileMetadata {
                encrypted_key: enc_data.wrapped_content_key.encrypted_key,
                iv: enc_data.content_encryption_iv,
                material_desc,
            })
        }
        None => None,
    };
    Ok((digest, file_metadata))
}

/// One Azure routing-HEAD attempt (Get Blob Properties) for size + metadata.
/// 403 fast-fails as `AzureAttemptError::SasExpired` so the refresh layer can
/// rotate the SAS before re-driving; non-403 transients retry in-line.
async fn azure_head_attempt(
    client: &reqwest::Client,
    full_url: &str,
    base: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<reqwest::Response, AzureAttemptError<AzureDownloadError>> {
    let policy = azure_403_fastfail_policy(base);
    let result = cloud_http::run_within_deadline(
        &policy,
        deadline,
        permit,
        |elapsed, budget| AzureDownloadError::DeadlineExceeded {
            elapsed,
            budget,
            location: Location::default(),
        },
        |remaining_policy| async move {
            azure_request_with_retry(|| client.head(full_url), Method::HEAD, &remaining_policy)
                .await
                .map_err(AzureDownloadError::from)
        },
    )
    .await;
    match result {
        Ok(response) => Ok(response),
        Err(AzureDownloadError::AzureHttp {
            status_code, body, ..
        }) => Err(map_http_to_attempt(
            status_code,
            body,
            &url_host_and_path(full_url),
            |status_code, body| AzureDownloadError::AzureHttp {
                status_code,
                body,
                location: Location::default(),
            },
        )),
        Err(other) => Err(AzureAttemptError::Other(other)),
    }
}

/// Wraps `azure_range_download` for the refresh layer: a 403 on any range
/// (expired SAS) fast-fails as `SasExpired`, so the whole ranged download
/// re-drives with a fresh SAS (whole-download restart, like the PUT multipart
/// path); other errors pass through as `Other`.
#[allow(clippy::too_many_arguments)]
async fn azure_range_attempt(
    client: &reqwest::Client,
    full_url: &str,
    content_length: u64,
    chunk_size: u64,
    multipart: MultipartParams,
    base: &RetryPolicy,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    transfer: &TransferOp,
) -> Result<cloud_http::CloudSpilledBody, AzureAttemptError<AzureDownloadError>> {
    let policy = azure_403_fastfail_policy(base);
    azure_range_download(
        client,
        full_url,
        content_length,
        chunk_size,
        multipart,
        &policy,
        unsafe_file_write,
        spill_target,
        transfer,
    )
    .await
    .map_err(|e| match e {
        AzureDownloadError::AzureHttp {
            status_code: 403,
            body,
            ..
        } => map_http_to_attempt(
            403,
            body,
            &url_host_and_path(full_url),
            // 403 always maps to SasExpired, so this closure is never invoked.
            |status_code, body| AzureDownloadError::AzureHttp {
                status_code,
                body,
                location: Location::default(),
            },
        ),
        other => AzureAttemptError::Other(other),
    })
}

/// Downloads a file from Azure and returns a [`CloudStreamingDownload`] whose
/// `body` yields the ciphertext via a sync `Read`. A HEAD probe (Python /
/// JDBC / ODBC parity) yields the blob size + metadata: blobs at or above the
/// multipart's multipart threshold are fetched with parallel ranged GETs into
/// a tempfile (read back through `SpilledReader`); smaller ones stream a
/// single GET straight off the network. On a 403 the `refresher` (if any)
/// rotates the SAS and the HEAD + GET retry with fresh credentials.
#[cfg(any(test, feature = "test-utils"))]
#[allow(clippy::too_many_arguments)]
pub async fn download_from_azure_streaming(
    stage_info: &StageInfo,
    filename: &str,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<CloudStreamingDownload, AzureDownloadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let file_permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    download_from_azure_streaming_admitted(
        stage_info,
        filename,
        multipart,
        policy,
        unsafe_file_write,
        spill_target,
        tx,
        transfer,
        deadline,
        file_permit,
    )
    .await
}

enum AzureFileDownload {
    Streamed {
        response: reqwest::Response,
        cse_info: Option<CseDownloadInfo>,
        content_length: u64,
    },
    Ranged {
        cse_info: Option<CseDownloadInfo>,
        content_length: u64,
        url: String,
    },
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_from_azure_streaming_admitted(
    stage_info: &StageInfo,
    filename: &str,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<CloudStreamingDownload, AzureDownloadError> {
    // Build the client once (TLS config is creds-independent); only the SAS in
    // `stage_info.creds` rotates on refresh.
    let client = create_azure_client(
        stage_info,
        tx.http_client
            .and_then(cloud_http::StorageHttpClient::reqwest),
    )
    .await?;
    let key = format!("{}{filename}", stage_info.key_prefix);

    // The routing HEAD and the single GET run INSIDE the refresh closure, so
    // an expired-SAS 403 rotates the SAS and re-drives. Ranged assembly drops
    // the file permit first so per-range acquires can run.
    let attempt = |creds: CloudCredentials| {
        let stage_info = with_creds(stage_info, creds);
        let key = key.clone();
        let client = client.clone();
        let base = policy.clone();
        let file_permit = &file_permit;
        async move {
            let (url, sas_token) = resolve_url_and_token(&stage_info, &key)
                .map_err(|e| AzureAttemptError::Other(AzureDownloadError::from(e)))?;
            let full_url = build_sas_url(&url, sas_token.reveal());

            // Routing HEAD for size + metadata; 403 fast-fails to SasExpired.
            let head = azure_head_attempt(&client, &full_url, &base, deadline, file_permit).await?;
            // Read the size from Content-Length rather than reqwest's
            // `content_length()`, unreliable for HEAD (no body). Real Azure always
            // sends Content-Length on Get Blob Properties.
            let content_length = head
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let (digest, file_metadata) =
                parse_azure_file_metadata(head.headers()).map_err(AzureAttemptError::Other)?;
            let cse_info = CseDownloadInfo::from_headers(file_metadata, digest);

            if multipart.should_chunk(content_length) {
                return Ok(AzureFileDownload::Ranged {
                    cse_info,
                    content_length,
                    url,
                });
            }

            let response = azure_get_attempt(&client, &full_url, &base, deadline, file_permit)
                .await
                .map_err(|e| e.map_other(AzureDownloadError::from))?;
            Ok(AzureFileDownload::Streamed {
                response,
                cse_info,
                content_length,
            })
        }
    };

    let result = run_azure_with_sas_refresh(
        tx.refresher,
        &stage_info.creds,
        "GET",
        |e| azure_download_error::StageInfoRefreshSnafu.into_error(e),
        |status_code, body| AzureDownloadError::AzureHttp {
            status_code,
            body,
            location: Location::default(),
        },
        attempt,
    )
    .await;

    if let Err(AzureDownloadError::StageInfoRefresh { ref source, .. }) = result {
        tracing::error!(reason = %source, "Azure SAS refresh failed; streaming download aborted");
    }

    match result? {
        AzureFileDownload::Streamed {
            response,
            cse_info,
            content_length,
        } => {
            let (reader, producer_abort) =
                cloud_http::spawn_admitted_byte_stream_producer(response, file_permit);
            let handle = reader.bytes_read_handle();
            Ok(CloudStreamingDownload {
                cloud_byte_count: content_length as i64,
                cse_info,
                cloud_bytes_read: handle,
                body: cloud_http::CloudDownloadBody::Streamed {
                    reader: Box::new(reader),
                    producer_abort,
                },
            })
        }
        AzureFileDownload::Ranged {
            cse_info,
            content_length,
            url,
        } => {
            drop(file_permit);
            let chunk_size = multipart::compute_part_size(content_length, &MultipartConfig::AZURE)
                .context(azure_download_error::FileTooLargeSnafu)?;
            tracing::debug!(
                "Azure ranged download: content_length={content_length} \
                 chunk_size={chunk_size} concurrency={}",
                multipart.concurrency
            );
            let range_attempt = |creds: CloudCredentials| {
                let client = client.clone();
                let url = url.clone();
                let base = policy.clone();
                let transfer = transfer.clone();
                async move {
                    let sas = match &creds {
                        CloudCredentials::Azure { sas_token } => sas_token,
                        _ => {
                            return Err(AzureAttemptError::Other(AzureDownloadError::from(
                                AzureRequestError::MissingAzureCredentials,
                            )));
                        }
                    };
                    let full_url = build_sas_url(&url, sas.reveal());
                    azure_range_attempt(
                        &client,
                        &full_url,
                        content_length,
                        chunk_size,
                        multipart,
                        &base,
                        unsafe_file_write,
                        spill_target,
                        &transfer,
                    )
                    .await
                }
            };
            let spilled = run_azure_with_sas_refresh(
                tx.refresher,
                &stage_info.creds,
                "GET",
                |e| azure_download_error::StageInfoRefreshSnafu.into_error(e),
                |status_code, body| AzureDownloadError::AzureHttp {
                    status_code,
                    body,
                    location: Location::default(),
                },
                range_attempt,
            )
            .await?;
            Ok(CloudStreamingDownload {
                cloud_byte_count: content_length as i64,
                cse_info,
                cloud_bytes_read: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
                body: cloud_http::CloudDownloadBody::Spilled(spilled),
            })
        }
    }
}

/// Downloads a file from Azure with a single unranged GET, returning a
/// [`CloudStreamingDownload`] whose body streams straight off the network.
///
/// Unlike [`download_from_azure_streaming`], this never HEAD-probes the blob
/// size or routes to ranged GETs — always one GET, any size. That trades
/// away parallelism and resumability for a single round-trip, the same
/// tradeoff PR2a accepted for S3's zero-disk path
/// (`file_manager::open_azure_download_stream`).
pub(super) async fn azure_get_streaming(
    stage_info: &StageInfo,
    filename: &str,
    policy: &RetryPolicy,
    refresher: Option<&dyn StageInfoRefresher>,
    transfer: &TransferOp,
) -> Result<CloudStreamingDownload, AzureDownloadError> {
    let (response, permit) =
        azure_get_with_refresh(stage_info, filename, policy, refresher, transfer).await?;

    let (digest, file_metadata) = parse_azure_file_metadata(response.headers())?;
    Ok(CloudStreamingDownload::from_admitted_reqwest_response(
        response,
        permit,
        digest,
        file_metadata,
    ))
}

/// Downloads the blob with parallel ranged GETs into a pre-allocated file,
/// returning the assembled [`CloudSpilledBody`](cloud_http::CloudSpilledBody).
/// Ranges are fetched under `multipart`'s shared request budget and written at
/// their absolute offset, so out-of-order completion is fine. Thin wrapper
/// around the shared [`cloud_http::assemble_ranged_download`] helper.
#[allow(clippy::too_many_arguments)]
async fn azure_range_download(
    client: &reqwest::Client,
    full_url: &str,
    content_length: u64,
    chunk_size: u64,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    unsafe_file_write: bool,
    target: cloud_http::CloudSpillTarget<'_>,
    transfer: &TransferOp,
) -> Result<cloud_http::CloudSpilledBody, AzureDownloadError> {
    let mk_temp_err = |detail: String| azure_download_error::TempFileSnafu { detail }.build();

    cloud_http::assemble_ranged_download(
        content_length,
        chunk_size,
        multipart.concurrency,
        target,
        unsafe_file_write,
        mk_temp_err,
        mk_temp_err,
        move |range| async move {
            azure_get_range(client, full_url, &range, policy, transfer).await
        },
    )
    .await
}

/// Ranged GET of `[range.start, range.end]`, returning the body bytes.
/// One `RangedGet` permit covers open, retries, and full body collection.
async fn azure_get_range(
    client: &reqwest::Client,
    full_url: &str,
    range: &multipart::DownloadRange,
    policy: &RetryPolicy,
    transfer: &TransferOp,
) -> Result<Bytes, AzureDownloadError> {
    let range_header = format!("bytes={}-{}", range.start, range.end);
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline.acquire(transfer, RequestKind::RangedGet).await?;
    let bytes = cloud_http::run_within_deadline(
        policy,
        deadline,
        &permit,
        |elapsed, budget| AzureDownloadError::DeadlineExceeded {
            elapsed,
            budget,
            location: Location::default(),
        },
        |remaining_policy| async move {
            let response = azure_request_with_retry(
                || {
                    client
                        .get(full_url)
                        .header(reqwest::header::RANGE, &range_header)
                },
                Method::GET,
                &remaining_policy,
            )
            .await?;
            // A body-read failure after a successful response maps to the same
            // SAS-scrubbed transport error the buffered `download_from_azure` uses.
            response.bytes().await.map_err(|e| {
                AzureDownloadError::from(AzureRequestError::Http {
                    detail: sanitize_sas(e.to_string()),
                })
            })
        },
    )
    .await?;
    // The 206-vs-200 / truncation guard (bytes.len() == expected) lives in the
    // shared cloud_http::assemble_ranged_download, applied uniformly to all clouds.
    Ok(bytes)
}

/// Removes SAS token signature values from a string to prevent credential leakage in logs.
/// Handles multiple `sig=` occurrences (e.g., when error bodies echo URLs more than once).
fn sanitize_sas(input: String) -> String {
    let mut result = String::with_capacity(input.len());
    let mut remaining = input.as_str();
    while let Some(start) = remaining.find("sig=") {
        result.push_str(&remaining[..start]);
        result.push_str("sig=REDACTED");
        let value_start = start + 4;
        let value_end = remaining[value_start..]
            .find('&')
            .map(|i| value_start + i)
            .unwrap_or(remaining.len());
        remaining = &remaining[value_end..];
    }
    result.push_str(remaining);
    result
}

/// Host + path of a URL for logging, dropping the entire query string (SAS
/// `sig`/`sv`/`se`/… included) per `ud-log-url-in-error-host-and-path`.
/// `sanitize_sas` remains for scrubbing unstructured error-body text.
fn url_host_and_path(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|u| format!("{}{}", u.host_str().unwrap_or("<unknown-host>"), u.path()))
        .unwrap_or_else(|_| "<unparseable-url>".to_string())
}

// --- Error types ---

/// Internal error for shared helpers (retry, client creation, URL resolution).
/// Converted into `AzureUploadError` or `AzureDownloadError` via `From` impls.
#[derive(Debug, Snafu)]
enum AzureRequestError {
    #[snafu(display("Azure HTTP error: {detail}"))]
    Http { detail: String },
    #[snafu(display("Azure request failed: HTTP {status_code}: {body}"))]
    AzureHttp { status_code: u16, body: String },
    #[snafu(display("Missing Azure credentials"))]
    MissingAzureCredentials,
    #[snafu(display("Missing Azure metadata: {field}"))]
    MissingMetadata { field: String },
    #[snafu(display("Azure retry exhausted: {detail}"))]
    RetryExhausted { detail: String },
    #[snafu(display("Azure request deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded { elapsed: Duration, budget: Duration },
    #[snafu(display("Azure request transfer admission refused"))]
    Admission { source: AcquireError },
}

impl From<AcquireWaitError> for AzureRequestError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => AdmissionSnafu.into_error(source),
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                DeadlineExceededSnafu { elapsed, budget }.build()
            }
        }
    }
}

impl From<AzureRequestError> for AzureUploadError {
    fn from(e: AzureRequestError) -> Self {
        match e {
            AzureRequestError::Http { detail } => azure_upload_error::HttpSnafu { detail }.build(),
            AzureRequestError::AzureHttp { status_code, body } => {
                azure_upload_error::AzureHttpSnafu { status_code, body }.build()
            }
            AzureRequestError::MissingAzureCredentials => {
                azure_upload_error::MissingAzureCredentialsSnafu.build()
            }
            AzureRequestError::MissingMetadata { field } => {
                azure_upload_error::MissingMetadataSnafu { field }.build()
            }
            AzureRequestError::RetryExhausted { detail } => {
                azure_upload_error::RetryExhaustedSnafu { detail }.build()
            }
            AzureRequestError::DeadlineExceeded { elapsed, budget } => {
                azure_upload_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
            AzureRequestError::Admission { source } => {
                azure_upload_error::AdmissionSnafu.into_error(source)
            }
        }
    }
}

impl From<AzureRequestError> for AzureDownloadError {
    fn from(e: AzureRequestError) -> Self {
        match e {
            AzureRequestError::Http { detail } => {
                azure_download_error::HttpSnafu { detail }.build()
            }
            AzureRequestError::AzureHttp { status_code, body } => {
                azure_download_error::AzureHttpSnafu { status_code, body }.build()
            }
            AzureRequestError::MissingAzureCredentials => {
                azure_download_error::MissingAzureCredentialsSnafu.build()
            }
            AzureRequestError::MissingMetadata { field } => {
                azure_download_error::MissingMetadataSnafu { field }.build()
            }
            AzureRequestError::RetryExhausted { detail } => {
                azure_download_error::RetryExhaustedSnafu { detail }.build()
            }
            AzureRequestError::DeadlineExceeded { elapsed, budget } => {
                azure_download_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
            AzureRequestError::Admission { source } => {
                azure_download_error::AdmissionSnafu.into_error(source)
            }
        }
    }
}

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum AzureUploadError {
    #[snafu(display("Failed to read upload source data"))]
    SourceIo {
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure HTTP error: {detail}"))]
    Http {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure request failed: HTTP {status_code}: {body}"))]
    AzureHttp {
        status_code: u16,
        body: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to serialize Azure metadata"))]
    Serialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing Azure credentials"))]
    MissingAzureCredentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing Azure metadata: {field}"))]
    MissingMetadata {
        field: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure retry exhausted: {detail}"))]
    RetryExhausted {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure upload deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure upload transfer admission refused"))]
    Admission {
        source: AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("File too large for Azure block-blob upload"))]
    FileTooLarge {
        #[snafu(source(from(multipart::FileTooLargeError, Box::new)))]
        source: Box<multipart::FileTooLargeError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh Azure stage credentials after 403"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
}

impl From<AcquireWaitError> for AzureUploadError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => {
                azure_upload_error::AdmissionSnafu.into_error(source)
            }
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                azure_upload_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
        }
    }
}

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum AzureDownloadError {
    #[snafu(display("Azure HTTP error: {detail}"))]
    Http {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure request failed: HTTP {status_code}: {body}"))]
    AzureHttp {
        status_code: u16,
        body: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to deserialize Azure metadata"))]
    Deserialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing Azure metadata: {field}"))]
    MissingMetadata {
        field: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid Azure header value"))]
    InvalidHeaderValue {
        source: reqwest::header::ToStrError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing Azure credentials"))]
    MissingAzureCredentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure retry exhausted: {detail}"))]
    RetryExhausted {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure download deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Azure download transfer admission refused"))]
    Admission {
        source: AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Object too large to download from Azure"))]
    FileTooLarge {
        #[snafu(source(from(multipart::FileTooLargeError, Box::new)))]
        source: Box<multipart::FileTooLargeError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to stage Azure ranged download to a temp file: {detail}"))]
    TempFile {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh Azure stage credentials after 403"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
}

impl From<AcquireWaitError> for AzureDownloadError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => {
                azure_download_error::AdmissionSnafu.into_error(source)
            }
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                azure_download_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
        }
    }
}

// --- Unit tests ---

#[cfg(test)]
mod tests {
    use super::super::governor_test_util::{
        HANG_GUARD, notified_soon, start_stalled_206_range_server, wait_until,
    };
    use super::super::multipart::MultipartParams;
    use super::super::prepared_upload_with_digest;
    use super::*;
    use crate::config::param_registry::DEFAULT_PUT_GET_MAX_ATTEMPTS;
    use crate::config::retry::Jitter;
    use crate::sensitive::SensitiveString;
    use bytes::Bytes;
    use std::time::Duration;

    // Zero-backoff test policy lives in `file_manager::internal` so the in-crate
    // and external integration tests share one definition (the base put/get
    // policy; `azure_403_fastfail_policy` derives the per-attempt policy from it).
    // Aliased so call sites read `test_policy(..)`.
    use crate::file_manager::internal::FakeStageInfoRefresher;
    use crate::file_manager::internal::azure_test_retry_policy as test_policy;
    use md5::{Digest as _, Md5};

    fn blob_md5(body: &[u8]) -> String {
        BASE64_ENGINE.encode(Md5::digest(body))
    }

    fn unique_key_prefix() -> String {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        format!(
            "p{}/",
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    /// Prefix-anchored blob path for this stage. Parallel tests can share a
    /// loopback port; unscoped wiremock matchers then count a neighbour's
    /// requests against `.expect(N)`.
    fn isolate_path(stage: &StageInfo) -> String {
        format!("^/{}/{}", stage.bucket, stage.key_prefix)
    }

    fn make_stage_info(overrides: StageInfoOverrides) -> StageInfo {
        StageInfo {
            location_type: super::super::types::LocationType::Azure,
            bucket: overrides.bucket.unwrap_or("my-container".to_string()),
            key_prefix: overrides.key_prefix.unwrap_or_else(unique_key_prefix),
            region: overrides.region.unwrap_or("eastus2".to_string()),
            creds: overrides.creds.unwrap_or(CloudCredentials::Azure {
                sas_token: SensitiveString::from("fake-sas-token"),
            }),
            endpoint: overrides.endpoint,
            presigned_url: None,
            use_virtual_url: false,
            use_regional_url: false,
            use_s3_regional_url: false,
            transport: crate::file_manager::StageTransport {
                tls_config: crate::tls::config::TlsConfig::default(),
                crl_manager: crate::crl::CrlManager::new().connection_crl(),
                root_store_provider: crate::tls::RootStoreProvider::new(),
                proxy_config: crate::tls::config::ProxyConfig::default(),
                transfer: crate::governor::Governor::new().register_command(1),
            },
            storage_account: overrides
                .storage_account
                .or(Some("mystorageaccount".to_string())),
        }
    }

    #[derive(Default)]
    struct StageInfoOverrides {
        bucket: Option<String>,
        key_prefix: Option<String>,
        region: Option<String>,
        creds: Option<CloudCredentials>,
        endpoint: Option<String>,
        storage_account: Option<String>,
    }

    // ---------------------------------------------------------------
    // 1. URL construction
    // ---------------------------------------------------------------

    #[test]
    fn url_default_endpoint() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "https://mystorageaccount.blob.core.windows.net/my-container/prefix/file.csv.gz"
        );
    }

    #[test]
    fn url_custom_endpoint_with_blob_prefix() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("blob.core.usgovcloudapi.net".to_string()),
            ..Default::default()
        });
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "https://mystorageaccount.blob.core.usgovcloudapi.net/my-container/prefix/file.csv.gz"
        );
    }

    #[test]
    fn url_custom_endpoint_without_blob_prefix() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("core.chinacloudapi.cn".to_string()),
            ..Default::default()
        });
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "https://mystorageaccount.blob.core.chinacloudapi.cn/my-container/prefix/file.csv.gz"
        );
    }

    #[test]
    fn url_endpoint_without_trailing_slash() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("core.windows.net".to_string()),
            ..Default::default()
        });
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "https://mystorageaccount.blob.core.windows.net/my-container/prefix/file.csv.gz"
        );
    }

    #[test]
    fn url_missing_storage_account() {
        let mut stage = make_stage_info(StageInfoOverrides::default());
        stage.storage_account = None;
        let result = build_azure_url(&stage, "prefix/file.csv.gz");
        assert!(result.is_err());
    }

    #[test]
    fn url_with_nested_path() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let url = build_azure_url(&stage, "deep/nested/path/file.csv.gz").unwrap();
        assert!(url.contains("deep/nested/path/file.csv.gz"));
    }

    // ---------------------------------------------------------------
    // 2. SAS token handling
    // ---------------------------------------------------------------

    #[test]
    fn sas_url_appends_token() {
        let url = build_sas_url(
            "https://example.blob.core.windows.net/c/f",
            "sv=2021&sig=abc",
        );
        assert_eq!(
            url,
            "https://example.blob.core.windows.net/c/f?sv=2021&sig=abc"
        );
    }

    #[test]
    fn sas_url_strips_leading_question_mark() {
        let url = build_sas_url(
            "https://example.blob.core.windows.net/c/f",
            "?sv=2021&sig=abc",
        );
        assert_eq!(
            url,
            "https://example.blob.core.windows.net/c/f?sv=2021&sig=abc"
        );
    }

    #[test]
    fn resolve_with_sas_token() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let (url, token) = resolve_url_and_token(&stage, "prefix/file.csv.gz").unwrap();
        assert!(url.starts_with("https://mystorageaccount.blob.core.windows.net/"));
        assert_eq!(token.reveal(), "fake-sas-token");
    }

    #[test]
    fn resolve_with_s3_creds_returns_error() {
        let stage = make_stage_info(StageInfoOverrides {
            creds: Some(CloudCredentials::S3 {
                aws_key_id: "key".into(),
                aws_secret_key: SensitiveString::from("secret"),
                aws_token: Some(SensitiveString::from("token")),
            }),
            ..Default::default()
        });
        let result = resolve_url_and_token(&stage, "prefix/file.csv.gz");
        assert!(matches!(
            result,
            Err(AzureRequestError::MissingAzureCredentials)
        ));
    }

    // ---------------------------------------------------------------
    // 3. Retry policy configuration
    // ---------------------------------------------------------------

    fn base_policy() -> RetryPolicy {
        use crate::config::param_store::ParamStore;
        RetryPolicy::put_get(&ParamStore::new())
    }

    #[test]
    fn azure_403_fastfail_policy_excludes_403_from_retryable() {
        // Even if the caller's base policy lists 403 as retryable, the per-attempt
        // policy must exclude it so an expired-SAS 403 fast-fails to the refresh
        // layer instead of being inline-retried.
        let mut base = base_policy();
        base.extra_retryable_statuses.insert(403);
        let policy = azure_403_fastfail_policy(&base);
        assert!(
            !policy.extra_retryable_statuses.contains(&403),
            "403 must be excluded so it fast-fails to the SAS-refresh layer"
        );
    }

    #[test]
    fn azure_403_fastfail_policy_preserves_user_backoff_and_extra_statuses() {
        // Regression guard: the per-attempt policy must carry the caller's
        // backoff, jitter, max_elapsed, max_attempts, and user-configured extra
        // retryable statuses unchanged — only 403 is removed. The previous
        // implementation rebuilt from `RetryPolicy::default()`, silently dropping
        // all of these (mirrors GCS's `gcs_retry_policy_preserves_*` guard).
        let mut base = base_policy();
        base.max_attempts = 25;
        base.extra_retryable_statuses.insert(429);
        let policy = azure_403_fastfail_policy(&base);
        assert_eq!(policy.max_attempts, 25, "max_attempts preserved");
        assert_eq!(
            policy.max_elapsed, base.max_elapsed,
            "max_elapsed preserved"
        );
        assert_eq!(
            policy.backoff.base, base.backoff.base,
            "backoff base preserved"
        );
        assert_eq!(
            policy.backoff.cap, base.backoff.cap,
            "backoff cap preserved"
        );
        assert_eq!(
            policy.backoff.factor, base.backoff.factor,
            "backoff factor preserved"
        );
        assert!(
            matches!(policy.backoff.jitter, Jitter::Decorrelated),
            "jitter preserved (not forced to None)"
        );
        assert!(
            policy.extra_retryable_statuses.contains(&429),
            "user-configured extra retryable status preserved"
        );
    }

    // ---------------------------------------------------------------
    // 4. SAS token sanitization
    // ---------------------------------------------------------------

    #[test]
    fn sanitize_sas_redacts_signature() {
        let input =
            "https://acct.blob.core.windows.net/c/f?sv=2021&sig=secret123&se=2026".to_string();
        let result = sanitize_sas(input);
        assert_eq!(
            result,
            "https://acct.blob.core.windows.net/c/f?sv=2021&sig=REDACTED&se=2026"
        );
    }

    #[test]
    fn sanitize_sas_handles_sig_at_end() {
        let input = "https://acct.blob.core.windows.net/c/f?sv=2021&sig=secret123".to_string();
        let result = sanitize_sas(input);
        assert_eq!(
            result,
            "https://acct.blob.core.windows.net/c/f?sv=2021&sig=REDACTED"
        );
    }

    #[test]
    fn sanitize_sas_no_sig_unchanged() {
        let input = "no signature here".to_string();
        let result = sanitize_sas(input);
        assert_eq!(result, "no signature here");
    }

    #[test]
    fn sanitize_sas_redacts_multiple_occurrences() {
        let input = "url1?sig=secret1&se=2026 url2?sig=secret2&se=2027".to_string();
        let result = sanitize_sas(input);
        assert!(!result.contains("secret1"));
        assert!(!result.contains("secret2"));
        assert!(result.contains("sig=REDACTED"));
    }

    #[test]
    fn url_endpoint_with_scheme_is_used_directly() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("http://127.0.0.1:10000".to_string()),
            ..Default::default()
        });
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "http://127.0.0.1:10000/my-container/prefix/file.csv.gz"
        );
    }

    #[test]
    fn url_endpoint_with_https_scheme_is_used_directly() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("https://azurite.local:10000".to_string()),
            ..Default::default()
        });
        let url = build_azure_url(&stage, "prefix/file.csv.gz").unwrap();
        assert_eq!(
            url,
            "https://azurite.local:10000/my-container/prefix/file.csv.gz"
        );
    }

    // ---------------------------------------------------------------
    // 5. URL with special characters (uses shared percent_encode_path)
    // ---------------------------------------------------------------

    #[test]
    fn url_encodes_special_chars_in_key() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let url = build_azure_url(&stage, "dir/my file (1).csv").unwrap();
        assert_eq!(
            url,
            "https://mystorageaccount.blob.core.windows.net/my-container/dir/my%20file%20%281%29.csv"
        );
    }

    // ---------------------------------------------------------------
    // 6. Upload status enum
    // ---------------------------------------------------------------

    #[test]
    fn upload_status_display() {
        assert_eq!(UploadStatus::Uploaded.to_string(), "UPLOADED");
        assert_eq!(UploadStatus::Skipped.to_string(), "SKIPPED");
    }

    // ---------------------------------------------------------------
    // 7. Pre-upload HEAD probe and skip-decision
    //
    // Contract: HEAD is issued only when at least one skip branch could
    // fire (`!overwrite || skip_upload_on_content_match`), and the skip
    // is keyed on either remote existence or remote-vs-local digest
    // equality. Six tests cover every row of the truth table.
    // ---------------------------------------------------------------

    use wiremock::matchers::{header, method, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Builds a `StageInfo` whose `endpoint` is the mock server URI, so
    /// `build_azure_url` routes the SAS-signed URL straight at the mock.
    fn mock_stage(mock_uri: &str) -> StageInfo {
        StageInfo {
            location_type: super::super::types::LocationType::Azure,
            bucket: "test-container".to_string(),
            key_prefix: unique_key_prefix(),
            region: "eastus2".to_string(),
            creds: CloudCredentials::Azure {
                sas_token: SensitiveString::from("sv=2021-08-06&sig=test-secret-sig&se=2099-01-01"),
            },
            endpoint: Some(mock_uri.to_string()),
            presigned_url: None,
            use_virtual_url: false,
            use_regional_url: false,
            use_s3_regional_url: false,
            transport: crate::file_manager::StageTransport {
                tls_config: crate::tls::config::TlsConfig::default(),
                crl_manager: crate::crl::CrlManager::new().connection_crl(),
                root_store_provider: crate::tls::RootStoreProvider::new(),
                proxy_config: crate::tls::config::ProxyConfig::default(),
                transfer: crate::governor::Governor::new().register_command(1),
            },
            storage_account: Some("test".to_string()),
        }
    }

    // ---- Refresh-on-403: predicate, marker, and HEAD-recovery coverage ----
    // (Restored from PR #248; the GET-redrive proof lands with the per-range
    // work.)

    fn azure_creds(sig: &str) -> CloudCredentials {
        CloudCredentials::Azure {
            sas_token: SensitiveString::from(format!("sv=2021&sig={sig}&se=2099")),
        }
    }

    fn identity_refresh_map(
        e: crate::file_manager::types::StageInfoRefreshError,
    ) -> AzureUploadError {
        AzureUploadError::StageInfoRefresh {
            source: Box::new(e),
            location: Location::default(),
        }
    }

    #[test]
    fn is_expired_sas_error_fires_on_any_403() {
        assert!(is_expired_sas_error(403));
    }

    #[test]
    fn is_expired_sas_error_ignores_non_403() {
        assert!(!is_expired_sas_error(200));
        assert!(!is_expired_sas_error(404));
        assert!(!is_expired_sas_error(500));
        assert!(!is_expired_sas_error(401));
    }

    #[test]
    fn blob_exists_precondition_accepts_documented_azure_shapes() {
        assert!(is_blob_exists_precondition_error(412, ""));
        assert!(is_blob_exists_precondition_error(
            412,
            "<Error><Code>ConditionNotMet</Code></Error>"
        ));
        assert!(is_blob_exists_precondition_error(
            409,
            "<Error><Code>BlobAlreadyExists</Code></Error>"
        ));
    }

    #[test]
    fn blob_exists_precondition_rejects_unrelated_conflicts() {
        assert!(!is_blob_exists_precondition_error(409, ""));
        assert!(!is_blob_exists_precondition_error(
            409,
            "<Error><Code>LeaseIdMissing</Code></Error>"
        ));
        assert!(!is_blob_exists_precondition_error(
            412,
            "<Error><Code>LeaseConditionNotMet</Code></Error>"
        ));
    }

    #[tokio::test]
    async fn azure_sas_refresher_refresh_returns_false_when_cache_unchanged() {
        // No arm_rotation: the fake returns the current (unchanged) cached_at
        // generation, so AzureSasRefresher sees no advance and returns
        // Ok(false), letting execute_with_refresh propagate the original error.
        let fake = FakeStageInfoRefresher::new(azure_creds("SIG1"));
        let mut sas_refresher = AzureSasRefresher::new(&fake, identity_refresh_map);

        let rotated = crate::refresh::Refresher::refresh(&mut sas_refresher)
            .await
            .unwrap();

        assert!(!rotated, "unchanged cache → false (no rotation)");
        assert_eq!(
            fake.refresh_call_count(),
            1,
            "fake called exactly once even though nothing was stored"
        );
    }

    #[tokio::test]
    async fn azure_sas_refresher_refresh_returns_true_when_cache_rotates() {
        let fake = FakeStageInfoRefresher::new(azure_creds("SIG1"));
        fake.arm_rotation(azure_creds("SIG2"));
        let mut sas_refresher = AzureSasRefresher::new(&fake, identity_refresh_map);

        let rotated = crate::refresh::Refresher::refresh(&mut sas_refresher)
            .await
            .unwrap();

        assert!(rotated, "rotation → true");
    }

    /// Regression for the HEAD-bypass bug: a default PUT (!overwrite) whose
    /// pre-upload HEAD probe hits an expired-SAS 403 must REFRESH and retry,
    /// not fail closed before the PUT. Fails on the pre-fix code (HEAD ran
    /// outside the refresh closure → terminal, no refresh); passes after.
    #[tokio::test(flavor = "multi_thread")]
    async fn head_403_with_refresher_refreshes_then_uploads_when_not_overwrite() {
        use wiremock::Request;
        const ORIGINAL_SIG: &str = "sig=ORIGINAL-EXPIRED";
        const REFRESHED_SIG: &str = "sig=REFRESHED-FRESH";
        let original_sas = format!("sv=2021-08-06&{ORIGINAL_SIG}&se=2099-01-01");
        let refreshed_sas = format!("sv=2021-08-06&{REFRESHED_SIG}&se=2099-01-01");

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(CloudCredentials::Azure {
                sas_token: SensitiveString::from(original_sas.clone()),
            }),
            ..Default::default()
        });
        // HEAD: 403 with the expired SAS; 404 (blob absent) once refreshed.
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(404)
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;
        // PUT succeeds only with the refreshed SAS.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403)
                }
            })
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("default PUT must refresh the expired SAS on the HEAD 403 and upload");
        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(
            fake.refresh_call_count(),
            1,
            "exactly one refresh for the single HEAD-403 recovery"
        );

        let requests = server.received_requests().await.unwrap_or_default();
        assert!(
            requests
                .iter()
                .any(|r| r.method.as_str() == "PUT" && r.url.as_str().contains(REFRESHED_SIG)),
            "the PUT after refresh must carry the refreshed SAS"
        );
    }

    /// A refresh-mechanism failure logs once at `error!`, naming the failure
    /// reason. The GET download path shares this contract.
    #[tokio::test(flavor = "multi_thread")]
    #[tracing_test::traced_test]
    async fn put_refresh_mechanism_failure_logs_at_error_naming_reason() {
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        // Every PUT 403s → triggers a refresh; the refresh itself is armed to fail.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(403).set_body_string("expired"))
            .mount(&server)
            .await;
        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_failure("GS re-issue rejected in test");

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("d").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            result.is_err(),
            "a refresh-mechanism failure must be terminal"
        );
        assert!(
            logs_contain("Azure SAS refresh failed; upload aborted"),
            "refresh-mechanism failure must log at error! (upload aborted)"
        );
        assert!(
            logs_contain("GS re-issue rejected in test"),
            "the error! log must name the refresh-failure reason"
        );
    }

    /// A 403 that survives the refresh (the fresh SAS is still rejected) logs once
    /// at `warn!`, carrying the status and a SAS-redacted URL (no signature leaks).
    #[tokio::test(flavor = "multi_thread")]
    #[tracing_test::traced_test]
    async fn put_terminal_403_after_refresh_logs_at_warn_with_redacted_url() {
        const REFRESHED_SIG: &str = "sig=REFRESHED-STILL-BAD";
        let refreshed_sas = format!("sv=2021&{REFRESHED_SIG}&se=2099");
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL-EXPIRED")),
            ..Default::default()
        });
        // Every PUT 403s, even with the refreshed SAS: refresh rotates once, the
        // retry still 403s, and the terminal 403 surfaces after the refresh.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(403).set_body_string("still denied"))
            .mount(&server)
            .await;
        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("d").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "a 403 surviving the refresh must be terminal; got {result:?}"
        );
        assert!(
            logs_contain("failed terminally with 403 after SAS refresh"),
            "a terminal 403 must log at warn!"
        );
        assert!(
            !logs_contain("REFRESHED-STILL-BAD") && !logs_contain("ORIGINAL-EXPIRED"),
            "the warn! log's URL must be SAS-redacted (no sig value)"
        );
    }

    /// Symmetric-GET regression: a 403 on the streaming download's routing HEAD
    /// (expired SAS) must refresh and re-drive, not fail closed. Fails on the
    /// pre-fix code (routing HEAD ran outside the refresh layer). The ranged-GET
    /// path shares this closure + `azure_range_attempt`'s 403 mapping; a wire
    /// test for the ranged branch (Range-request mocking) is a follow-up.
    #[tokio::test(flavor = "multi_thread")]
    async fn streaming_get_routing_head_403_with_refresher_recovers() {
        use wiremock::Request;
        const ORIGINAL_SIG: &str = "sig=ORIGINAL-EXPIRED";
        const REFRESHED_SIG: &str = "sig=REFRESHED-FRESH";
        const BLOB_BODY: &[u8] = b"WHOLE-BLOB-BODY";
        let original_sas = format!("sv=2021-08-06&{ORIGINAL_SIG}&se=2099-01-01");
        let refreshed_sas = format!("sv=2021-08-06&{REFRESHED_SIG}&se=2099-01-01");

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(CloudCredentials::Azure {
                sas_token: SensitiveString::from(original_sas.clone()),
            }),
            ..Default::default()
        });
        // Routing HEAD: 403 with the expired SAS; 200 once refreshed.
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(200).insert_header(AZURE_META_SFC_DIGEST, "test-digest")
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;
        // Single GET (content-length below threshold): 200 body once refreshed.
        Mock::given(method("GET"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(200).set_body_bytes(BLOB_BODY.to_vec())
                } else {
                    ResponseTemplate::new(403)
                }
            })
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let dl = download_from_azure_streaming(
            &stage,
            "file.csv",
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Temp {
                dir: std::env::temp_dir().as_path(),
                cleanup: None,
            },
            TransferCtx::with_refresher(&fake as &dyn StageInfoRefresher),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("streaming GET must refresh on the routing-HEAD 403 and succeed");

        // `into_reader()` on a `Streamed` body drains a `cloud_http::StreamReader`,
        // whose `Read` impl calls `blocking_recv` — only valid off the tokio
        // runtime (see `StreamReader`'s doc comment), so the read happens on a
        // blocking-pool thread here, mirroring how the production download path
        // (`write_cloud_download`) always drives it inside `spawn_blocking`.
        let body = tokio::task::spawn_blocking(move || -> Vec<u8> {
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut dl.body.into_reader().expect("into_reader"), &mut body)
                .expect("read body after re-drive");
            body
        })
        .await
        .expect("blocking read task must not panic");
        assert_eq!(
            body, BLOB_BODY,
            "body after re-drive must match served bytes"
        );
        assert_eq!(
            fake.refresh_call_count(),
            1,
            "exactly one refresh for the single routing-HEAD 403"
        );
        let reqs = server.received_requests().await.unwrap_or_default();
        assert!(
            reqs.iter()
                .any(|r| r.method.as_str() == "HEAD" && r.url.as_str().contains(REFRESHED_SIG)),
            "the re-driven HEAD must carry the refreshed SAS"
        );
    }

    /// GET with no refresher: a routing-HEAD 403 terminates as `AzureHttp` 403
    /// (no refresh, no inline 403 retry, no hang) — symmetric with the PUT
    /// no-refresher test.
    #[tokio::test(flavor = "multi_thread")]
    async fn streaming_get_403_no_refresher_terminates() {
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(
                ResponseTemplate::new(403)
                    .set_body_string("Server failed to authenticate the request."),
            )
            .mount(&server)
            .await;

        let result = download_from_azure_streaming(
            &stage,
            "file.csv",
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Temp {
                dir: std::env::temp_dir().as_path(),
                cleanup: None,
            },
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;
        // `CloudStreamingDownload` is not Debug; assert on the extracted error.
        let err = result.err();
        assert!(
            matches!(
                &err,
                Some(AzureDownloadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "routing-HEAD 403 + no refresher must terminate as AzureHttp 403; got: {err:?}"
        );
    }

    /// Scenario 1: existence-only branch — `!overwrite && exists` returns
    /// `Skipped` without issuing a PUT. Mirrors UD's pre-gap behaviour and
    /// guards against regression in the `send_head_to_azure_blob` refactor.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_when_overwrite_false_and_blob_exists() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// The HEAD result is only an optimization: if a concurrent writer creates
    /// the blob after HEAD returns 404, `If-None-Match: *` makes the PUT fail
    /// atomically and the upload path preserves the public `Skipped` outcome.
    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_single_put_maps_toctou_412_to_skipped() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(header("If-None-Match", "*"))
            .respond_with(ResponseTemplate::new(412))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a failed conditional create is a normal skip outcome");

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_single_put_maps_blob_already_exists_409_to_skipped() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(header("If-None-Match", "*"))
            .respond_with(
                ResponseTemplate::new(409)
                    .set_body_string("<Error><Code>BlobAlreadyExists</Code></Error>"),
            )
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("BlobAlreadyExists is a normal conditional-create skip");

        assert_eq!(status, UploadStatus::Skipped);
    }

    /// Scenario 2: HEAD elision — `overwrite=true && skip_match=false`
    /// proves UD doesn't waste a round-trip on the path Python wastes on.
    /// `Mock::given(method("HEAD")).expect(0)` is the load-bearing
    /// assertion: a HEAD against this stage's objects fails the test.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_head_issued_when_overwrite_true_and_skip_match_false() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(header("x-ms-blob-type", "BlockBlob"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);

        let requests = mock
            .received_requests()
            .await
            .expect("wiremock should retain received requests");
        let put = requests
            .iter()
            .find(|request| request.headers.contains_key("x-ms-blob-type"))
            .expect("the upload should issue one PUT");
        assert!(
            !put.headers.contains_key(reqwest::header::IF_NONE_MATCH),
            "overwrite=true must not attach If-None-Match"
        );
    }

    /// Scenario 3: content-match branch — when the remote `sfcdigest`
    /// equals the local digest, the upload is skipped. Uses the *real*
    /// `compute_sha256_digest` output rather than a synthetic value so
    /// that a future change to the digest format on either side fails
    /// here, not silently in production.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_when_overwrite_true_and_skip_match_true_and_digests_match() {
        use super::super::encryption::compute_sha256_digest;

        let source = ByteSource::Bytes(b"hello-azure".to_vec().into());
        let real_digest = compute_sha256_digest(&source).expect("digest computation");

        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(AZURE_META_SFC_DIGEST, real_digest.as_str()),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            PreparedUpload {
                source: source.into(),
                digest: real_digest,
                cse: None,
            }
            .into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// Scenario 4: content-mismatch — same flags as scenario 3, but the
    /// remote `sfcdigest` differs from the local one. Different content
    /// cannot be skipped over; upload must proceed.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_overwrite_true_and_skip_match_true_and_digests_differ() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(
                ResponseTemplate::new(200).insert_header(AZURE_META_SFC_DIGEST, "remote-digest"),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Scenario 5: 404 on HEAD — blob doesn't exist. Even with the flag
    /// on, there is no remote header to compare, so the upload runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_skip_match_true_and_head_404() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Scenario 6: HEAD returns 200 but the `sfcdigest` user-metadata
    /// header is absent — e.g. the blob was uploaded by a tool that
    /// doesn't write Snowflake's custom header. Cannot compare digests,
    /// so the content-match branch must NOT skip.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_skip_match_true_and_head_200_without_sfcdigest_header() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    // ---------------------------------------------------------------
    // 8. Skip-decision isolation tests live in `file_manager::tests`
    //    (`classify_*`), since the decision is shared across clouds.
    // ---------------------------------------------------------------

    // ---------------------------------------------------------------
    // 9. Parametrized fail-open over HEAD error classes — only 404 is
    //    covered by the existing scenarios. A regression that
    //    misclassifies any of {403, 5xx, transport, malformed-header}
    //    as a successful match would silently preserve stale stage
    //    content (data-correctness, not perf).
    // ---------------------------------------------------------------

    /// Helper: assert that overwrite=true + skip_match=true against the
    /// configured HEAD response results in an `Uploaded` status (PUT runs
    /// exactly once). The matching local digest in the request would skip
    /// IF the HEAD parser misread the error class as a successful 200 with
    /// a matching digest.
    async fn assert_failopen_uploads(head_response: ResponseTemplate) {
        use super::super::encryption::compute_sha256_digest;
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(head_response)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let source = ByteSource::Bytes(b"hello-azure".to_vec().into());
        let real_digest = compute_sha256_digest(&source).expect("digest");
        let status = upload_to_azure_or_skip(
            PreparedUpload {
                source: source.into(),
                digest: real_digest,
                cse: None,
            }
            .into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failopen_403_uploads() {
        assert_failopen_uploads(ResponseTemplate::new(403)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failopen_500_uploads() {
        assert_failopen_uploads(ResponseTemplate::new(500)).await;
    }

    /// Malformed `x-ms-meta-sfcdigest` — non-ASCII bytes make `to_str()`
    /// fail in `send_head_to_azure_blob`; the digest is dropped to `None`
    /// and the comparison can't match. Must fall through to upload.
    #[tokio::test(flavor = "multi_thread")]
    async fn failopen_malformed_sfcdigest_header_uploads() {
        // Non-ASCII bytes (0xFF) — invalid as an HTTP header value's str view.
        let head =
            ResponseTemplate::new(200).insert_header(AZURE_META_SFC_DIGEST, "\u{00ff}invalid-utf8");
        assert_failopen_uploads(head).await;
    }

    /// Transport error: connect to a server URI that no mock is bound to.
    /// `reqwest`'s `send().await` returns `Err`, mapping to `None` in
    /// `send_head_to_azure_blob` (the documented fail-open path).
    #[tokio::test(flavor = "multi_thread")]
    async fn failopen_transport_error_uploads() {
        use super::super::encryption::compute_sha256_digest;
        // Pick a port unlikely to be bound. We never start a server here.
        let stage = mock_stage("http://127.0.0.1:1");
        let source = ByteSource::Bytes(b"hello-azure".to_vec().into());
        let real_digest = compute_sha256_digest(&source).expect("digest");

        // Note: `azure_request_with_retry` for the PUT will also fail since
        // the same address is unreachable. The point of this test is to
        // exercise the HEAD failure path, not assert PUT success — so we
        // expect an error, but the failure mode must be "PUT was attempted",
        // not "skip fired silently". The result type is the proxy: an Ok
        // here would mean skip fired (data loss); an Err means we tried to
        // PUT and the network failed (correct fail-open behaviour).
        let result = upload_to_azure_or_skip(
            PreparedUpload {
                source: source.into(),
                digest: real_digest,
                cse: None,
            }
            .into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;
        assert!(
            result.is_err(),
            "transport-error fail-open must reach PUT (which then errors), not silently skip; got: {result:?}"
        );
    }
    // ---------------------------------------------------------------
    // 10. Azure PUT omits Content-Encoding-class headers
    // ---------------------------------------------------------------
    //
    // Asserts the wire-level outcome directly: neither `Content-Encoding`
    // nor `x-ms-blob-content-encoding` reaches Azure on a single-shot PUT.
    // Catches regressions where a reqwest default, middleware, or a future
    // `default_headers(...)` configuration silently re-introduces one of
    // these headers.

    #[tokio::test]
    async fn azure_put_omits_content_encoding_headers() {
        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });

        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .mount(&mock)
            .await;

        let body = b"hello world";
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(body)),
            digest: "0".repeat(64),
            cse: None,
        };

        // overwrite=true skips the existence-check HEAD probe so the
        // first request the mock sees is the PUT we want to inspect.
        upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "file.dat",
            true,
            false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("upload should succeed against the mock");

        let received = mock
            .received_requests()
            .await
            .expect("mock should have captured requests");
        let put = received
            .iter()
            .find(|r| r.method.as_str() == "PUT")
            .expect("a PUT request should have been received");

        // Positive presence checks: required headers must still be sent.
        // Without these, a regression that silently strips ALL headers
        // would also pass the absent-checks below.
        assert!(
            put.headers.get("x-ms-blob-type").is_some(),
            "x-ms-blob-type must be present on Azure PUT"
        );
        assert!(
            put.headers.get(AZURE_META_SFC_DIGEST).is_some(),
            "{AZURE_META_SFC_DIGEST} must be present on Azure PUT"
        );
        assert_eq!(
            put.headers
                .get(CONTENT_MD5)
                .expect("Content-MD5 must be present on Azure PUT")
                .to_str()
                .expect("Content-MD5 must be an ASCII header"),
            blob_md5(body)
        );
        assert_eq!(
            put.headers
                .get(AZURE_BLOB_CONTENT_MD5)
                .expect("x-ms-blob-content-md5 must be present on Azure PUT")
                .to_str()
                .expect("blob MD5 must be an ASCII header"),
            blob_md5(body)
        );

        // Absence checks: neither Content-Encoding nor its blob-metadata
        // variant may appear. `http::HeaderMap::get` is case-insensitive —
        // one check covers both `content-encoding` and `Content-Encoding`.
        assert!(
            put.headers.get("content-encoding").is_none(),
            "Content-Encoding must be absent on Azure PUT (got {:?})",
            put.headers.get("content-encoding")
        );
        assert!(
            put.headers.get("x-ms-blob-content-encoding").is_none(),
            "x-ms-blob-content-encoding must be absent on Azure PUT (got {:?})",
            put.headers.get("x-ms-blob-content-encoding")
        );
    }

    // ---------------------------------------------------------------
    // 11. HEAD fail-CLOSED + retry
    //
    // HEAD probe runs through `azure_request_with_retry`, retrying
    // transient 5xx / transport / 403 up to `max_attempts`. After
    // exhaustion (or on a non-retryable, non-404 status), the probe
    // surfaces `Err`; `upload_to_azure_or_skip` then dispatches:
    //   - `!overwrite`            => fail-CLOSED (refuse to clobber).
    //   - skip_match (overwrite)  => fail-OPEN (waste a PUT, not data).
    // ---------------------------------------------------------------

    /// Transient 5xx on first HEAD, 200 on second. Existence skip fires.
    #[tokio::test(flavor = "multi_thread")]
    async fn head_retries_on_transient_5xx_then_succeeds() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        // First HEAD: 503 (matches once, then exhausts via up_to_n_times).
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&mock)
            .await;
        // Subsequent HEADs (after the priority-1 mock exhausts): 200.
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200))
            .with_priority(2)
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("retry should recover and existence skip should fire");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// 403 + !overwrite, no refresher: the HEAD probe fast-fails the expired
    /// SAS to the refresh layer (no inline 403 retry — that is the bug this
    /// change fixes). With no refresher to rotate against, it surfaces
    /// terminally as `AzureHttp` 403 (fail-CLOSED). HEAD runs once; PUT never.
    #[tokio::test(flavor = "multi_thread")]
    async fn head_403_without_refresher_fails_closed_when_not_overwrite() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;
        assert!(
            matches!(
                &result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "403 + !overwrite + no refresher must fail-CLOSED terminally as AzureHttp 403 (fast-fail, no inline 403 retry, no PUT); got: {result:?}"
        );
    }

    /// 403 + skip_match (overwrite=true), no refresher: the HEAD probe
    /// fast-fails once (no inline 403 retry) and falls through to PUT
    /// (fail-OPEN — a missed skip is just bandwidth, and the PUT refreshes on
    /// its own 403 if the SAS is expired). HEAD runs once; PUT runs and succeeds.
    #[tokio::test(flavor = "multi_thread")]
    async fn head_403_fails_open_to_put_when_skip_match() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&mock)
            .await;
        // The skip_match path falls through to PUT on a HEAD failure (fail-OPEN),
        // rather than surfacing the HEAD error (fail-CLOSED).
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("skip_match 403 HEAD should fail-OPEN to PUT");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Persistent 5xx + !overwrite: same fail-CLOSED outcome as the 403
    /// case, but via the *default* retryable set (no `extra_retryable_statuses`
    /// dependency).
    #[tokio::test(flavor = "multi_thread")]
    async fn head_fails_closed_on_persistent_5xx_when_not_overwrite() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(503))
            .expect(DEFAULT_PUT_GET_MAX_ATTEMPTS as u64)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;
        assert!(
            matches!(
                &result,
                Err(AzureUploadError::RetryExhausted { detail, .. }) if detail.contains("503")
            ),
            "persistent 5xx + !overwrite must fail-CLOSED with RetryExhausted carrying \"503\" in detail after retry exhaustion; got: {result:?}"
        );
    }

    /// Non-retryable non-404 (401) + !overwrite: probe returns `Err`
    /// immediately (no retry). HEAD-count = 1 pins the no-retry rule;
    /// PUT `expect(0)` pins fail-CLOSED.
    #[tokio::test(flavor = "multi_thread")]
    async fn head_fails_closed_immediately_on_non_retryable_4xx_when_not_overwrite() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock)
            .await;

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("local-digest").into(),
            &stage,
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;
        assert!(
            matches!(
                &result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 401,
                    ..
                })
            ),
            "non-retryable non-404 status + !overwrite must fail-CLOSED with AzureHttp{{401}} on first attempt; got: {result:?}"
        );
    }

    // ---------------------------------------------------------------
    // Block-blob multipart upload + ranged download (wiremock)
    // ---------------------------------------------------------------

    use wiremock::Request;
    use wiremock::matchers::query_param;

    /// `MultipartParams` with a 1-byte threshold so any non-empty body takes
    /// the block-blob path.
    fn always_multipart() -> MultipartParams {
        MultipartParams {
            upload_part_size: MultipartConfig::AZURE.default_part,
            ..MultipartParams::from_server(Some(1), Some(4))
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_parts_each_get_a_full_retry_budget() {
        const PART_COUNT: u64 = 4;
        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(201).set_delay(Duration::from_millis(350)))
            .expect(PART_COUNT)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let prepared = AzurePreparedUpload::from(PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                4u8;
                25 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        });
        let multipart = MultipartParams {
            upload_part_size: MultipartConfig::AZURE.default_part,
            ..MultipartParams::from_server(Some(1), Some(1))
        };
        let mut policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);
        policy.max_elapsed = Some(Duration::from_secs(1));
        let started = Instant::now();

        upload_to_azure_or_skip(
            prepared,
            &stage,
            "file.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            multipart,
            &policy,
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("each sequential block should receive its own retry budget");

        assert!(
            started.elapsed() > policy.max_elapsed.unwrap(),
            "the aggregate upload must exceed one part's retry budget"
        );
    }

    /// A 9 MiB SSE body splits into two Azure blocks (8 + 1 MiB) at the
    /// 8 MiB default block size: `Put Block` ×2 then one `Put Block List`.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_block_blob_upload_stages_blocks_then_commits() {
        // Derive the block count from the SAME part-size logic production uses,
        // so a block-size change adjusts the expectation instead of turning a
        // magic `.expect(N)` into a silent bug detector (review §S-C).
        const BODY_LEN: usize = 9 << 20;
        let chunk = multipart::compute_part_size(BODY_LEN as u64, &MultipartConfig::AZURE)
            .expect("compute Azure part size");
        let expected_blocks = (BODY_LEN as u64).div_ceil(chunk);

        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });

        // Put Block: PUT ?comp=block&blockid=...
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(201))
            .expect(expected_blocks)
            .mount(&mock)
            .await;

        // Put Block List: PUT ?comp=blocklist — must carry the digest metadata.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;

        let body = vec![3u8; BODY_LEN];
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(body.clone())),
            digest: "0".repeat(64),
            cse: None,
        };

        upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "file.dat",
            true,
            false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("block-blob upload should succeed against the mock");

        let received = mock.received_requests().await.unwrap();
        let commit = received
            .iter()
            .find(|r| {
                r.url
                    .query_pairs()
                    .any(|(k, v)| k == "comp" && v == "blocklist")
            })
            .expect("a Put Block List commit must be sent");
        assert!(
            commit.headers.get(AZURE_META_SFC_DIGEST).is_some(),
            "digest metadata must ride on the block-list commit"
        );
        assert_eq!(
            commit
                .headers
                .get(AZURE_BLOB_CONTENT_MD5)
                .expect("blob MD5 must ride on the block-list commit")
                .to_str()
                .expect("blob MD5 must be an ASCII header"),
            blob_md5(&body)
        );
        assert!(
            !commit.headers.contains_key(reqwest::header::IF_NONE_MATCH),
            "overwrite=true must leave the block-list commit unconditional"
        );
    }

    /// The conditional-create guard belongs on `Put Block List`, the atomic
    /// visibility point for a block blob. A concurrent create after HEAD must
    /// reject the commit and preserve the existing blob.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_block_blob_commit_maps_toctou_412_to_skipped() {
        let mock = MockServer::builder().start().await;
        let stage = mock_stage(&mock.uri());

        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .and(header("If-None-Match", "*"))
            .respond_with(ResponseTemplate::new(412))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_azure_or_skip(
            PreparedUpload {
                source: ByteSource::Bytes(Bytes::from_static(b"x")).into(),
                digest: "local-digest".to_string(),
                cse: None,
            }
            .into(),
            &stage,
            "file.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a failed conditional block-list commit is a normal skip outcome");

        assert_eq!(status, UploadStatus::Skipped);
    }

    /// Cancelling mid-upload must issue no cleanup request at all — see
    /// `azure_multipart_upload` for why Azure needs none. Pinned so that absence
    /// stays deliberate: beside the S3 and GCS aborts it otherwise reads as an
    /// oversight a "consistency" change should fix.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_multipart_upload_registers_no_abort_on_cancel() {
        use std::sync::Arc;
        use tokio::sync::Notify;

        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });
        // Lets the cancel land while a block is genuinely in flight.
        let block_started = Arc::new(Notify::new());

        let started = block_started.clone();
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(move |_: &Request| {
                started.notify_one();
                ResponseTemplate::new(201).set_delay(Duration::from_secs(30))
            })
            .mount(&mock)
            .await;

        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);
        let trigger = {
            let block_started = block_started.clone();
            async move { block_started.notified().await }
        };

        let outcome = crate::apis::operation_ctx::cancelled_by(trigger, |_scope| {
            // Boxed to keep this large future off the frame — see clippy.toml.
            Box::pin(async move {
                let prepared = PreparedUpload {
                    source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                    3u8;
                    9 << 20
                ])),
                    digest: "0".repeat(64),
                    cse: None,
                };
                upload_to_azure_or_skip(
                    prepared.into(),
                    &stage,
                    "file.dat",
                    true,
                    false,
                    always_multipart(),
                    &policy,
                    // Neither refresher nor cleanup scope: Azure has no abort to
                    // register. The operation context driving the cancel is still real
                    // (`cancelled_by` owns it), so the cancel itself is live.
                    TransferCtx::default(),
                    &TransferOp::isolated_for_tests(),
                )
                .await
            })
        })
        .await;

        assert!(
            outcome.is_none(),
            "the stalled upload must be cancelled, not completed"
        );

        // No commit, and above all no DELETE or abort-shaped request.
        let received = mock.received_requests().await.unwrap();
        assert!(
            received
                .iter()
                .all(|r| r.method != wiremock::http::Method::DELETE),
            "Azure must not issue any DELETE on cancellation"
        );
        assert!(
            !received.iter().any(|r| r
                .url
                .query_pairs()
                .any(|(k, v)| k == "comp" && v == "blocklist")),
            "a cancelled upload must never commit the block list"
        );
    }

    /// Block-level coalescing (R4 / Gherkin S6 / S10) proven against the REAL
    /// single-flight coordinator: N concurrent blocks all start with an expired
    /// SAS, all 403, and must collapse into exactly ONE GS re-issue — not N.
    ///
    /// `FakeStageInfoRefresher` cannot show this (it does not model
    /// single-flight — concurrent callers past its armed rotation get a no-op),
    /// so this drives the production `SnowflakeStageInfoRefresher` via
    /// `test_counting_coordinator`. Deterministic: the mock 403s any PUT
    /// carrying the stale sig and 201s the fresh sig, so every block 403s on its
    /// first attempt regardless of scheduling, and the coordinator's `inflight`
    /// slot + 10-min window guarantee the fetch fires once.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_concurrent_block_403s_coalesce_into_one_refresh() {
        use crate::apis::database_driver_v1::test_counting_coordinator;
        use crate::file_manager::types::StageInfoSnapshot;
        use std::sync::atomic::Ordering;
        const FRESH_SIG: &str = "sig=fresh-rotated";

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        // Put Block: 403 while the SAS is stale, 201 once refreshed.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(FRESH_SIG) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;
        // Put Block List commit (carries the fresh SAS after the refresh).
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        // Real coordinator seeded with the stale SAS; the single stubbed GS
        // fetch rotates the cache to the fresh SAS and bumps the counter.
        let (coordinator, fetch_calls) = test_counting_coordinator(
            StageInfoSnapshot::creds_only(azure_creds("stale-expired")),
            StageInfoSnapshot::creds_only(azure_creds("fresh-rotated")),
        );

        // 9 MiB → 2 blocks (8+1) at the 8 MiB default; concurrency 4 ≥ 2, so
        // both fire their first (stale) PUT concurrently.
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                7u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "big.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&coordinator),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("concurrent block 403s must refresh once and upload");

        assert_eq!(
            fetch_calls.load(Ordering::SeqCst),
            1,
            "N concurrent block 403s must coalesce into exactly one GS re-issue"
        );

        // Prove the coalescing was genuinely exercised: ≥2 blocks 403'd on the
        // stale SAS (not a single block trivially refreshing).
        let reqs = server.received_requests().await.unwrap_or_default();
        let stale_block_403s = reqs
            .iter()
            .filter(|r| {
                r.method.as_str() == "PUT"
                    && r.url.as_str().contains("comp=block")
                    && !r.url.as_str().contains("blocklist")
                    && !r.url.as_str().contains(FRESH_SIG)
            })
            .count();
        assert!(
            stale_block_403s >= 2,
            "≥2 blocks must have 403'd concurrently for coalescing to be exercised; got {stale_block_403s}"
        );
    }

    /// Put Block 403 refresh must keep the already-held permit. Re-acquiring
    /// inside the SAS-refresh closure deadlocks when `data.parallel` is 1.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_block_403_refresh_with_command_parallel_one() {
        const REFRESHED_SIG: &str = "sig=REFRESHED-FRESH";
        let refreshed_sas = format!("sv=2021-08-06&{REFRESHED_SIG}&se=2099-01-01");

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL-EXPIRED")),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                9u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let transfer = crate::governor::Governor::new().register_command(1);
        let result = upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "parallel-one.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &transfer,
        )
        .await;

        assert!(
            result.is_ok(),
            "Put Block 403 refresh at command_parallel=1 must succeed without DeadlineExceeded; got {result:?}"
        );
        assert!(
            !matches!(result, Err(AzureUploadError::DeadlineExceeded { .. })),
            "must not DeadlineExceeded while waiting to re-acquire during SAS refresh"
        );
    }

    /// The `Put Block List` commit's own 403 must refresh + retry the commit,
    /// not fail the upload. Backs the commit wrapper: flipping multipart to a
    /// terminal `Other` without wrapping the commit would have regressed the
    /// pre-existing commit-403 recovery that the old whole-file restart gave.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_commit_403_refreshes_and_retries_commit() {
        const REFRESHED_SIG: &str = "sig=REFRESHED-FRESH";
        let refreshed_sas = format!("sv=2021-08-06&{REFRESHED_SIG}&se=2099-01-01");

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL-EXPIRED")),
            ..Default::default()
        });
        // Blocks always succeed; only the commit is made to 403 while stale.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                5u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "commit.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a commit 403 must refresh and retry the commit");

        assert_eq!(
            fake.refresh_call_count(),
            1,
            "exactly one refresh for the single commit 403"
        );
        let reqs = server.received_requests().await.unwrap_or_default();
        assert!(
            reqs.iter().any(|r| r.method.as_str() == "PUT"
                && r.url.as_str().contains("blocklist")
                && r.url.as_str().contains(REFRESHED_SIG)),
            "the commit retry must carry the refreshed SAS"
        );
    }

    /// Without a refresher, a block 403 is terminal — no retry, no whole-file
    /// restart — symmetric with the single-PUT no-refresher path.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_block_403_without_refresher_is_terminal() {
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(403).set_body_string("expired"))
            .mount(&server)
            .await;

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                9u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let result = upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "noref.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "block 403 with no refresher must be a terminal AzureHttp 403; got {result:?}"
        );
    }

    /// Commit-403 while the coalesce window is armed — the realistic
    /// SAS-expires-mid-upload state the commit wrapper's doc calls out. Blocks
    /// 403 on the stale SAS, refresh once (arming the 10-min window) and succeed;
    /// the commit then 403s and `refresh` finds the window armed, so it coalesces
    /// to the just-fetched generation and the upload terminates as a terminal
    /// Azure 403 WITHOUT a second GS fetch. Drives the REAL coordinator (a fake
    /// cannot model the window), asserting the ACTUAL outcome rather than the
    /// trivial no-block-refreshed-first recovery
    /// `multipart_commit_403_refreshes_and_retries_commit` covers.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_commit_403_in_armed_window_terminates_without_extra_fetch() {
        use crate::apis::database_driver_v1::test_counting_coordinator;
        use crate::file_manager::types::StageInfoSnapshot;
        use std::sync::atomic::Ordering;
        // `azure_creds("fresh-rotated")` signs the fresh SAS with this signature.
        const FRESH_SIG: &str = "sig=fresh-rotated";

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        // Blocks: 403 while stale, 201 once the SAS is refreshed.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(FRESH_SIG) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;
        // Commit: 403 even with the refreshed SAS — still rejected at commit time.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(403).set_body_string("still denied"))
            .mount(&server)
            .await;

        // Real coordinator: the one stubbed GS fetch rotates stale → fresh and
        // arms the coalesce window.
        let (coordinator, fetch_calls) = test_counting_coordinator(
            StageInfoSnapshot::creds_only(azure_creds("stale-expired")),
            StageInfoSnapshot::creds_only(azure_creds("fresh-rotated")),
        );

        // 9 MiB → 3 blocks; all 403 on the stale SAS and coalesce into ONE fetch.
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                6u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let result = upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "commit-window.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&coordinator),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "a commit 403 in the armed coalesce window must be a terminal Azure 403; got {result:?}"
        );
        assert_eq!(
            fetch_calls.load(Ordering::SeqCst),
            1,
            "the commit 403 must coalesce to the block refresh's generation — no second GS fetch"
        );
        // The commit was attempted with the REFRESHED SAS and still 403'd, so the
        // terminal outcome is the coalesce window, not a stale-SAS commit.
        let reqs = server.received_requests().await.unwrap_or_default();
        assert!(
            reqs.iter().any(|r| r.method.as_str() == "PUT"
                && r.url.as_str().contains("blocklist")
                && r.url.as_str().contains(FRESH_SIG)),
            "the commit must have been attempted with the refreshed SAS"
        );
    }

    /// Refresh-mechanism failure raised inside a block: the block 403s, the
    /// refresh itself fails, and the error surfaces as `StageInfoRefresh`
    /// with the `error!` "upload aborted" log — proving the block error survives
    /// the terminal-`Other` flip + outer fold (the multipart analogue of
    /// `put_refresh_mechanism_failure_logs_at_error_naming_reason`). A single
    /// block (2 MiB < the 8 MiB block size) keeps the outcome deterministic:
    /// exactly one 403 → one refresh.
    #[tokio::test(flavor = "multi_thread")]
    #[tracing_test::traced_test]
    async fn multipart_block_refresh_mechanism_failure_is_terminal_and_logs_error() {
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        // Every block PUT 403s → triggers a refresh; the refresh is armed to fail.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(403).set_body_string("expired"))
            .mount(&server)
            .await;
        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_failure("GS re-issue rejected during block upload");

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                8u8;
                2 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let result = upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "block-refresh-fail.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(result, Err(AzureUploadError::StageInfoRefresh { .. })),
            "a refresh-mechanism failure inside a block must surface as StageInfoRefresh; got {result:?}"
        );
        assert!(
            logs_contain("Azure SAS refresh failed; upload aborted"),
            "a block refresh-mechanism failure must log at error! (upload aborted)"
        );
        assert!(
            logs_contain("GS re-issue rejected during block upload"),
            "the error! log must name the refresh-failure reason"
        );
    }

    /// A block 403 that persists after the SAS is rotated: the fresh SAS is still
    /// rejected, so the block terminates as a terminal Azure 403 (the multipart
    /// analogue of `put_terminal_403_after_refresh_logs_at_warn_with_redacted_url`).
    /// A single block makes the rotate-then-still-403 sequence deterministic.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_block_403_surviving_refresh_is_terminal() {
        const REFRESHED_SIG: &str = "sig=REFRESHED-STILL-BAD";
        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL-EXPIRED")),
            ..Default::default()
        });
        // Every block PUT 403s, even after the SAS is rotated.
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(ResponseTemplate::new(403).set_body_string("still denied"))
            .mount(&server)
            .await;
        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(azure_creds("REFRESHED-STILL-BAD"));

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                8u8;
                2 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let result = upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "block-persist-403.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 403,
                    ..
                })
            ),
            "a block 403 surviving the refresh must be a terminal Azure 403; got {result:?}"
        );
        // The block was retried with the refreshed SAS, which still 403'd — the
        // rotation happened but did not recover.
        let reqs = server.received_requests().await.unwrap_or_default();
        assert!(
            reqs.iter().any(|r| r.method.as_str() == "PUT"
                && r.url.as_str().contains("comp=block")
                && r.url.as_str().contains(REFRESHED_SIG)),
            "the block must have been retried with the refreshed SAS (which still 403'd)"
        );
    }

    /// Per-block resume (Gherkin S9): a 403 on ONE block re-sends ONLY that
    /// block; the others are staged exactly once. The pre-PR-C whole-file
    /// restart would re-PUT every block, so `block_puts == chunks + 1` is the
    /// discriminator between per-block resume and whole-file restart.
    #[tokio::test(flavor = "multi_thread")]
    async fn multipart_403_on_one_block_resends_only_that_block() {
        use std::sync::atomic::{AtomicBool, Ordering};

        const BODY_LEN: usize = 9 << 20;
        let chunk = multipart::compute_part_size(BODY_LEN as u64, &MultipartConfig::AZURE)
            .expect("compute Azure part size");
        let expected_chunks = (BODY_LEN as u64).div_ceil(chunk);

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL")),
            ..Default::default()
        });
        // 403 the FIRST block PUT exactly once (whichever block wins the race);
        // 201 all others, incl. that block's retry. Counter-gated (not sig-gated)
        // so exactly ONE block 403s — isolating the single-block resume path.
        let fired = std::sync::Arc::new(AtomicBool::new(false));
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "block"))
            .respond_with(move |_req: &Request| {
                if fired.swap(true, Ordering::SeqCst) {
                    ResponseTemplate::new(201)
                } else {
                    ResponseTemplate::new(403).set_body_string("expired")
                }
            })
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .and(query_param("comp", "blocklist"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(azure_creds("REFRESHED"));

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                4u8;
                BODY_LEN
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        upload_to_azure_or_skip(
            prepared.into(),
            &stage,
            "one.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a single block 403 must resume just that block");

        assert_eq!(
            fake.refresh_call_count(),
            1,
            "exactly one refresh for the single block 403"
        );
        let block_puts = server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| {
                r.method.as_str() == "PUT"
                    && r.url.as_str().contains("comp=block")
                    && !r.url.as_str().contains("blocklist")
            })
            .count() as u64;
        assert_eq!(
            block_puts,
            expected_chunks + 1,
            "per-block resume: only the failed block is re-sent ({expected_chunks} blocks + 1 retry); \
             a whole-file restart would re-PUT all {expected_chunks}"
        );
    }

    /// A blob above the threshold is fetched with a ranged GET into a tempfile
    /// and re-read byte-for-byte through the returned reader.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_ranged_download_reassembles_blob() {
        use std::io::Read as _;

        let payload = b"hello ranged azure blob world".to_vec();
        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });

        // HEAD (Get Blob Properties) reports the size via Content-Length; the
        // body bytes drive that header (production reads the header, not the
        // body, on HEAD).
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; payload.len()]))
            .mount(&mock)
            .await;

        // The single range returns the whole payload.
        let body = payload.clone();
        Mock::given(method("GET"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&mock)
            .await;

        let spill = tempfile::tempdir().unwrap();
        let dl = download_from_azure_streaming(
            &stage,
            "file.dat",
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Temp {
                dir: spill.path(),
                cleanup: None,
            },
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("ranged download should succeed against the mock");

        assert_eq!(dl.cloud_byte_count, payload.len() as i64);
        let mut got = Vec::new();
        dl.body
            .into_reader()
            .unwrap()
            .read_to_end(&mut got)
            .unwrap();
        assert_eq!(got, payload, "reassembled blob must match the object");
    }

    /// Ranged-GET 403 wire test (review §S-D): the streaming download's ranged
    /// GET hits an expired-SAS 403, refreshes, and re-drives the whole download
    /// to success. PR-A moved the routing HEAD + ranged GET inside the refresh
    /// closure; this is the previously-missing regression proof for the ranged
    /// branch (the routing-HEAD branch is covered by
    /// `streaming_get_routing_head_403_with_refresher_recovers`).
    #[tokio::test(flavor = "multi_thread")]
    async fn streaming_ranged_get_403_with_refresher_recovers() {
        use std::io::Read as _;
        const REFRESHED_SIG: &str = "sig=REFRESHED-FRESH";
        let refreshed_sas = format!("sv=2021-08-06&{REFRESHED_SIG}&se=2099-01-01");
        let payload = b"hello ranged azure blob world".to_vec();

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            creds: Some(azure_creds("ORIGINAL-EXPIRED")),
            ..Default::default()
        });
        // HEAD (routing/size probe) always succeeds; only the ranged GET 403s.
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; payload.len()]))
            .mount(&server)
            .await;
        // Ranged GET: 403 while stale, 206 (whole range) once refreshed.
        let body = payload.clone();
        Mock::given(method("GET"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |req: &Request| {
                if req.url.as_str().contains(REFRESHED_SIG) {
                    ResponseTemplate::new(206).set_body_bytes(body.clone())
                } else {
                    ResponseTemplate::new(403)
                        .set_body_string("Server failed to authenticate the request.")
                }
            })
            .mount(&server)
            .await;

        let fake = FakeStageInfoRefresher::new(stage.creds.clone());
        fake.arm_rotation(CloudCredentials::Azure {
            sas_token: SensitiveString::from(refreshed_sas.clone()),
        });

        let spill = tempfile::tempdir().unwrap();
        let dl = download_from_azure_streaming(
            &stage,
            "file.dat",
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Temp {
                dir: spill.path(),
                cleanup: None,
            },
            TransferCtx::with_refresher(&fake as &dyn StageInfoRefresher),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a ranged-GET 403 must refresh and re-drive the download");

        assert_eq!(
            fake.refresh_call_count(),
            1,
            "exactly one refresh for the single ranged-GET 403"
        );
        let mut got = Vec::new();
        dl.body
            .into_reader()
            .unwrap()
            .read_to_end(&mut got)
            .unwrap();
        assert_eq!(got, payload, "reassembled blob must match after refresh");
    }

    /// A non-encrypted ranged Azure download assembles straight into the caller's
    /// `.part` file, which the caller renames to the destination on success.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_ranged_download_assembles_into_part_file() {
        let payload = b"azure ranged straight into dot part".to_vec();
        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });

        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; payload.len()]))
            .mount(&mock)
            .await;
        let body = payload.clone();
        Mock::given(method("GET"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&mock)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let dl = download_from_azure_streaming(
            &stage,
            "file.dat",
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Part(&part_path),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("ranged download should succeed against the mock");

        match dl.body {
            cloud_http::CloudDownloadBody::Spilled(cloud_http::CloudSpilledBody::Part(p)) => {
                assert_eq!(p, part_path, "the assembly file must be the caller's .part");
                assert_eq!(
                    std::fs::read(&p).unwrap(),
                    payload,
                    "the .part must hold the whole reassembled object"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = std::fs::metadata(&part_path).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o600, "ranged .part must be owner-only");
                }
            }
            _ => panic!("a non-encrypted ranged download must assemble into `.part`"),
        }
    }

    /// A failed ranged Azure download drains its in-flight writes and removes the
    /// `.part`, so a failure never leaves a partial file behind.
    #[tokio::test(flavor = "multi_thread")]
    async fn azure_ranged_download_failure_removes_part_file() {
        let mock = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(mock.uri()),
            ..Default::default()
        });

        // HEAD advertises 32 bytes, but every ranged GET returns a 4-byte body,
        // tripping the range-length guard and failing the download.
        Mock::given(method("HEAD"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 32]))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![0u8; 4]))
            .mount(&mock)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let result = download_from_azure_streaming(
            &stage,
            "file.dat",
            always_multipart(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            false,
            cloud_http::CloudSpillTarget::Part(&part_path),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(result.is_err(), "a short ranged GET must fail the download");
        assert!(
            !part_path.exists(),
            "a failed ranged download must not leave a `.part` file behind"
        );
    }

    fn policy_with_backoff(max_attempts: u32, backoff: Duration) -> RetryPolicy {
        use crate::config::retry::BackoffConfig;
        let mut p = test_policy(max_attempts);
        p.backoff = BackoffConfig {
            base: backoff,
            factor: 1.0,
            cap: backoff,
            jitter: Jitter::None,
        };
        p
    }

    use std::sync::Arc;
    use tokio::sync::Notify;

    async fn start_stalled_body_server(
        body_stalled: Arc<Notify>,
        release_body: Arc<Notify>,
    ) -> StageInfo {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stalled-body server");
        let address = listener.local_addr().expect("stalled-body address");
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept GET");
            let mut request = vec![0; 4096];
            let _ = socket.read(&mut request).await.expect("read GET");
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n1\r\na\r\n",
                )
                .await
                .expect("write stalled response");
            body_stalled.notify_one();
            release_body.notified().await;
            socket
                .write_all(b"0\r\n\r\n")
                .await
                .expect("finish stalled response");
        });
        make_stage_info(StageInfoOverrides {
            endpoint: Some(format!("http://{address}")),
            ..Default::default()
        })
    }

    /// Cap-1 concurrent ranged GET: the second range stays queued until the
    /// first range body is fully consumed.
    #[tokio::test(flavor = "current_thread")]
    async fn azure_ranged_get_respects_shared_in_flight_cap() {
        use crate::governor::Governor;

        let (url, first_headers, release_first_body) = start_stalled_206_range_server().await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let client = reqwest::Client::new();
        let range = multipart::DownloadRange { start: 0, end: 3 };
        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let get_a = tokio::spawn({
            let client = client.clone();
            let url = url.clone();
            let policy = policy.clone();
            async move { azure_get_range(&client, &url, &range, &policy, &op_a).await }
        });
        notified_soon(&first_headers).await;
        assert_eq!(governor.in_flight(), 1);

        let get_b = tokio::spawn({
            let client = client.clone();
            let url = url.clone();
            let policy = policy.clone();
            async move { azure_get_range(&client, &url, &range, &policy, &op_b).await }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        release_first_body.notify_one();
        get_a.await.expect("join A").expect("range A");
        get_b.await.expect("join B").expect("range B");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    /// Cap-1 concurrent whole-object GET: headers may complete while the body
    /// is still on the wire; the second command stays queued until the first
    /// producer reaches EOF (not merely response headers).
    #[tokio::test(flavor = "current_thread")]
    async fn azure_whole_object_get_respects_shared_in_flight_cap() {
        use crate::governor::Governor;
        use std::io::Read as _;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::sync::Notify;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stalled GET server");
        let address = listener.local_addr().expect("stalled GET address");
        let first_headers = Arc::new(Notify::new());
        let release_first_body = Arc::new(Notify::new());
        tokio::spawn({
            let first_headers = first_headers.clone();
            let release_first_body = release_first_body.clone();
            async move {
                let (mut first, _) = listener.accept().await.expect("accept GET A");
                let mut request = vec![0; 4096];
                let _ = first.read(&mut request).await.expect("read GET A");
                first
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n1\r\na\r\n",
                    )
                    .await
                    .expect("write GET A headers");
                first_headers.notify_one();
                release_first_body.notified().await;
                first
                    .write_all(b"3\r\nbcd\r\n0\r\n\r\n")
                    .await
                    .expect("finish GET A body");
                drop(first);

                let (mut second, _) = listener.accept().await.expect("accept GET B");
                let _ = second.read(&mut request).await.expect("read GET B");
                second
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd",
                    )
                    .await
                    .expect("respond GET B");
            }
        });

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(format!("http://{address}")),
            ..Default::default()
        });
        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let get_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                let dl = azure_get_streaming(&stage, "file.dat", &policy, None, &op_a)
                    .await
                    .expect("GET A");
                let reader = dl.body.into_reader().expect("reader A");
                tokio::task::spawn_blocking(move || {
                    let mut reader = reader;
                    let mut got = Vec::new();
                    reader.read_to_end(&mut got).expect("drain A");
                    got
                })
                .await
                .expect("join drain A")
            }
        });
        notified_soon(&first_headers).await;
        assert_eq!(governor.in_flight(), 1);

        let get_b = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                let dl = azure_get_streaming(&stage, "file.dat", &policy, None, &op_b)
                    .await
                    .expect("GET B");
                let reader = dl.body.into_reader().expect("reader B");
                tokio::task::spawn_blocking(move || {
                    let mut reader = reader;
                    let mut got = Vec::new();
                    reader.read_to_end(&mut got).expect("drain B");
                    got
                })
                .await
                .expect("join drain B")
            }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        release_first_body.notify_one();
        let got_a = get_a.await.expect("join A");
        let got_b = get_b.await.expect("join B");
        assert_eq!(got_a, b"abcd");
        assert_eq!(got_b, b"abcd");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    /// Cap-1 concurrent whole-object Put Blob: the second command stays queued
    /// until the first attempt is released.
    #[tokio::test(flavor = "current_thread")]
    async fn azure_put_blob_respects_shared_in_flight_cap() {
        use crate::governor::Governor;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::Notify;

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        let first_entered = Arc::new(Notify::new());
        let first_seen = Arc::new(AtomicBool::new(false));
        let (release_first, first_release) = std::sync::mpsc::channel::<()>();
        let first_release = Arc::new(std::sync::Mutex::new(first_release));
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with({
                let first_entered = first_entered.clone();
                let first_seen = first_seen.clone();
                move |_req: &Request| {
                    if !first_seen.swap(true, Ordering::SeqCst) {
                        first_entered.notify_one();
                        let _ = first_release.lock().expect("first response gate").recv();
                        ResponseTemplate::new(201)
                    } else {
                        ResponseTemplate::new(201)
                    }
                }
            })
            .expect(2)
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let upload_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_azure_or_skip(
                    prepared_upload_with_digest("cap-a").into(),
                    &stage,
                    "a.dat",
                    true,
                    false,
                    MultipartParams::default(),
                    &policy,
                    TransferCtx::default(),
                    &op_a,
                )
                .await
            }
        });
        first_entered.notified().await;
        assert_eq!(governor.in_flight(), 1);

        let upload_b = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_azure_or_skip(
                    prepared_upload_with_digest("cap-b").into(),
                    &stage,
                    "b.dat",
                    true,
                    false,
                    MultipartParams::default(),
                    &policy,
                    TransferCtx::default(),
                    &op_b,
                )
                .await
            }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);
        release_first.send(()).expect("release first response");

        upload_a.await.expect("join A").expect("operation A upload");
        upload_b.await.expect("join B").expect("operation B upload");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    /// Cap-1 concurrent Put Block / Put Block List path.
    #[tokio::test(flavor = "current_thread")]
    async fn azure_put_block_respects_shared_in_flight_cap() {
        use crate::governor::Governor;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::Notify;

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        let first_entered = Arc::new(Notify::new());
        let first_seen = Arc::new(AtomicBool::new(false));
        let (release_first, first_release) = std::sync::mpsc::channel::<()>();
        let first_release = Arc::new(std::sync::Mutex::new(first_release));
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with({
                let first_entered = first_entered.clone();
                let first_seen = first_seen.clone();
                move |_req: &Request| {
                    if !first_seen.swap(true, Ordering::SeqCst) {
                        first_entered.notify_one();
                        let _ = first_release.lock().expect("first response gate").recv();
                        ResponseTemplate::new(201)
                    } else {
                        ResponseTemplate::new(201)
                    }
                }
            })
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let upload_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_azure_or_skip(
                    prepared_upload_with_digest("block-a").into(),
                    &stage,
                    "a.dat",
                    true,
                    false,
                    always_multipart(),
                    &policy,
                    TransferCtx::default(),
                    &op_a,
                )
                .await
            }
        });
        first_entered.notified().await;
        assert_eq!(governor.in_flight(), 1);

        let upload_b = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_azure_or_skip(
                    prepared_upload_with_digest("block-b").into(),
                    &stage,
                    "b.dat",
                    true,
                    false,
                    always_multipart(),
                    &policy,
                    TransferCtx::default(),
                    &op_b,
                )
                .await
            }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);
        release_first.send(()).expect("release first response");

        upload_a.await.expect("join A").expect("operation A upload");
        upload_b.await.expect("join B").expect("operation B upload");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    #[tokio::test]
    async fn azure_put_blob_retains_permit_during_backoff() {
        use crate::governor::{Governor, RequestKind};

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(503).set_body_string("retry"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let policy = policy_with_backoff(3, Duration::from_millis(1500));

        let upload = upload_to_azure_or_skip(
            prepared_upload_with_digest("retry").into(),
            &stage,
            "retry.dat",
            true,
            false,
            MultipartParams::default(),
            &policy,
            TransferCtx::default(),
            &op_a,
        );
        tokio::pin!(upload);

        let wait_start = Instant::now();
        loop {
            tokio::select! {
                biased;
                result = &mut upload => {
                    panic!("upload finished before competing acquire: {result:?}");
                }
                _ = tokio::time::sleep(Duration::from_millis(5)) => {
                    let received = server.received_requests().await.unwrap_or_default().len();
                    let in_flight = governor.in_flight();
                    if received == 1 && in_flight == 1 {
                        break;
                    }
                    assert!(
                        received <= 1,
                        "backoff elapsed before it was observed (received={received}, in_flight={in_flight})"
                    );
                    assert!(
                        wait_start.elapsed() < HANG_GUARD,
                        "timed out waiting for first Azure PUT to enter backoff (received={received}, in_flight={in_flight})"
                    );
                }
            }
        }

        let competing = tokio::time::timeout(
            Duration::from_millis(80),
            op_b.acquire(RequestKind::WholeObjectPut),
        )
        .await;
        assert!(
            competing.is_err(),
            "competing acquire must remain blocked during backoff"
        );
        assert_eq!(governor.in_flight(), 1);

        upload.await.expect("upload succeeds on retry");
        assert_eq!(governor.in_flight(), 0);

        let after = tokio::time::timeout(
            Duration::from_secs(5),
            op_b.acquire(RequestKind::WholeObjectPut),
        )
        .await
        .expect("competing acquire must complete after retry sequence")
        .expect("granted");
        drop(after);
    }

    #[tokio::test]
    async fn azure_put_blob_terminal_error_releases_permit() {
        use crate::governor::Governor;

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op = governor.register_command(32);

        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("terminal").into(),
            &stage,
            "bad.dat",
            true,
            false,
            MultipartParams::default(),
            &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &op,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(AzureUploadError::AzureHttp {
                    status_code: 400,
                    ..
                })
            ),
            "terminal 400 must surface; got {result:?}"
        );
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
        let _next = op
            .acquire(crate::governor::RequestKind::WholeObjectPut)
            .await
            .expect("capacity must be free after terminal error");
    }

    #[test]
    fn azure_upload_adapters_map_deadline_to_dedicated_variant() {
        let elapsed = Duration::from_millis(12);
        let budget = Duration::from_millis(10);

        assert!(matches!(
            AzureUploadRetry.on_deadline_exceeded(elapsed, budget),
            AzureUploadError::DeadlineExceeded { .. }
        ));

        let put = AzurePutAttemptRetry {
            url_redacted: "https://example.blob.core.windows.net/container".into(),
        };
        assert!(matches!(
            put.on_deadline_exceeded(elapsed, budget),
            AzureAttemptError::Other(AzureUploadError::DeadlineExceeded { .. })
        ));
    }

    #[tokio::test]
    async fn azure_put_blob_deadline_is_dedicated_variant() {
        use crate::governor::{Governor, RequestKind};

        let server = MockServer::builder().start().await;
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(server.uri()),
            ..Default::default()
        });
        Mock::given(method("PUT"))
            .and(path_regex(isolate_path(&stage)))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let holder = governor.register_command(32);
        let blocked = governor.register_command(32);
        let _hold = holder.acquire(RequestKind::WholeObjectPut).await.unwrap();

        let mut policy = test_policy(2);
        policy.max_elapsed = Some(Duration::from_millis(40));
        let result = upload_to_azure_or_skip(
            prepared_upload_with_digest("deadline").into(),
            &stage,
            "deadline.dat",
            true,
            false,
            MultipartParams::default(),
            &policy,
            TransferCtx::default(),
            &blocked,
        )
        .await;
        assert!(
            matches!(result, Err(AzureUploadError::DeadlineExceeded { .. })),
            "expected DeadlineExceeded, got {result:?}"
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "no outbound PUT when admission waits past max_elapsed"
        );
    }

    #[tokio::test]
    async fn azure_head_and_put_share_one_permit() {
        use crate::governor::{Governor, RequestKind};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::sync::Notify;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind HEAD/PUT server");
        let address = listener.local_addr().expect("HEAD/PUT address");
        let head_seen = Arc::new(Notify::new());
        let release_head = Arc::new(Notify::new());
        let put_seen = Arc::new(Notify::new());
        let release_put = Arc::new(Notify::new());
        tokio::spawn({
            let head_seen = head_seen.clone();
            let release_head = release_head.clone();
            let put_seen = put_seen.clone();
            let release_put = release_put.clone();
            async move {
                let (mut head_socket, _) = listener.accept().await.expect("accept HEAD");
                let mut request = vec![0; 4096];
                let read = head_socket.read(&mut request).await.expect("read HEAD");
                assert!(request[..read].starts_with(b"HEAD "));
                head_seen.notify_one();
                release_head.notified().await;
                head_socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .expect("respond HEAD");
                drop(head_socket);

                let (mut put_socket, _) = listener.accept().await.expect("accept PUT");
                let read = put_socket.read(&mut request).await.expect("read PUT");
                assert!(request[..read].starts_with(b"PUT "));
                put_seen.notify_one();
                release_put.notified().await;
                put_socket
                    .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .expect("respond PUT");
            }
        });

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let upload_op = governor.register_command(32);
        let interposed_op = governor.register_command(32);
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(format!("http://{address}")),
            ..Default::default()
        });
        let upload = tokio::spawn(async move {
            upload_to_azure_or_skip(
                prepared_upload_with_digest("head-put").into(),
                &stage,
                "file.dat",
                false,
                false,
                MultipartParams::default(),
                &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
                TransferCtx::default(),
                &upload_op,
            )
            .await
        });
        head_seen.notified().await;
        assert_eq!(governor.in_flight(), 1);

        let interposed_acquired = Arc::new(Notify::new());
        let release_interposed = Arc::new(Notify::new());
        let interposed = tokio::spawn({
            let interposed_acquired = interposed_acquired.clone();
            let release_interposed = release_interposed.clone();
            async move {
                let permit = interposed_op
                    .acquire(RequestKind::WholeObjectGet)
                    .await
                    .expect("interposed permit");
                interposed_acquired.notify_one();
                release_interposed.notified().await;
                drop(permit);
            }
        });
        wait_until(|| governor.queued() == 1).await;
        release_head.notify_one();
        put_seen.notified().await;
        assert_eq!(
            governor.in_flight(),
            1,
            "HEAD and PUT for the same file share one ordinary permit"
        );
        assert_eq!(governor.queued(), 1);
        release_put.notify_one();

        upload
            .await
            .expect("join upload")
            .expect("HEAD then PUT upload");
        interposed_acquired.notified().await;
        release_interposed.notify_one();
        interposed.await.expect("join interposed");
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn azure_head_and_get_share_one_permit() {
        use crate::governor::{Governor, RequestKind};
        use std::io::Read as _;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::sync::Notify;

        const PAYLOAD: &[u8] = b"hello azure";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind HEAD/GET server");
        let address = listener.local_addr().expect("HEAD/GET address");
        let head_seen = Arc::new(Notify::new());
        let release_head = Arc::new(Notify::new());
        let get_seen = Arc::new(Notify::new());
        let release_get = Arc::new(Notify::new());
        tokio::spawn({
            let head_seen = head_seen.clone();
            let release_head = release_head.clone();
            let get_seen = get_seen.clone();
            let release_get = release_get.clone();
            async move {
                let (mut head_socket, _) = listener.accept().await.expect("accept HEAD");
                let mut request = vec![0; 4096];
                let read = head_socket.read(&mut request).await.expect("read HEAD");
                assert!(request[..read].starts_with(b"HEAD "));
                head_seen.notify_one();
                release_head.notified().await;
                head_socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            PAYLOAD.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .expect("respond HEAD");
                drop(head_socket);

                let (mut get_socket, _) = listener.accept().await.expect("accept GET");
                let read = get_socket.read(&mut request).await.expect("read GET");
                assert!(request[..read].starts_with(b"GET "));
                get_seen.notify_one();
                release_get.notified().await;
                get_socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                            PAYLOAD.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .expect("respond GET headers");
                get_socket
                    .write_all(PAYLOAD)
                    .await
                    .expect("respond GET body");
            }
        });

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let download_op = governor.register_command(32);
        let interposed_op = governor.register_command(32);
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some(format!("http://{address}")),
            ..Default::default()
        });
        let download = tokio::spawn(async move {
            let dl = download_from_azure_streaming(
                &stage,
                "file.dat",
                MultipartParams::default(),
                &test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS),
                false,
                cloud_http::CloudSpillTarget::Temp {
                    dir: tempfile::tempdir().unwrap().path(),
                    cleanup: None,
                },
                TransferCtx::default(),
                &download_op,
            )
            .await
            .expect("HEAD then GET download");
            let reader = dl.body.into_reader().expect("download reader");
            tokio::task::spawn_blocking(move || {
                let mut reader = reader;
                let mut got = Vec::new();
                reader.read_to_end(&mut got).expect("drain download");
                got
            })
            .await
            .expect("join drain download")
        });
        head_seen.notified().await;
        assert_eq!(governor.in_flight(), 1);

        let interposed_acquired = Arc::new(Notify::new());
        let release_interposed = Arc::new(Notify::new());
        let interposed = tokio::spawn({
            let interposed_acquired = interposed_acquired.clone();
            let release_interposed = release_interposed.clone();
            async move {
                let permit = interposed_op
                    .acquire(RequestKind::WholeObjectPut)
                    .await
                    .expect("interposed permit");
                interposed_acquired.notify_one();
                release_interposed.notified().await;
                drop(permit);
            }
        });
        wait_until(|| governor.queued() == 1).await;
        release_head.notify_one();
        get_seen.notified().await;
        assert_eq!(
            governor.in_flight(),
            1,
            "HEAD and GET for the same file share one ordinary permit"
        );
        assert_eq!(governor.queued(), 1);
        release_get.notify_one();

        let got = download.await.expect("join download");
        assert_eq!(got.as_slice(), PAYLOAD);
        interposed_acquired.notified().await;
        release_interposed.notify_one();
        interposed.await.expect("join interposed");
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn aborting_azure_streaming_get_releases_permit() {
        use crate::governor::{Governor, RequestKind};
        use std::sync::Arc;
        use tokio::sync::Notify;

        let body_stalled = Arc::new(Notify::new());
        let release_body = Arc::new(Notify::new());
        let stage = start_stalled_body_server(body_stalled.clone(), release_body.clone()).await;
        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let get_op = governor.register_command(32);
        let waiter_op = governor.register_command(32);
        let policy = test_policy(DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let download = azure_get_streaming(&stage, "file.dat", &policy, None, &get_op)
            .await
            .expect("open admitted GET");
        body_stalled.notified().await;
        let producer_abort = download.body.producer_abort().expect("producer abort");

        let waiter = tokio::spawn(async move {
            waiter_op
                .acquire(RequestKind::WholeObjectGet)
                .await
                .expect("waiter permit")
        });
        wait_until(|| governor.queued() == 1).await;
        producer_abort.abort();
        let waiter_permit = waiter.await.expect("join waiter");
        drop(waiter_permit);
        release_body.notify_one();
        assert_eq!(governor.in_flight(), 0);
    }
}
