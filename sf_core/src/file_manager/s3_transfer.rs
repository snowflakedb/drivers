use super::cloud_http;
use super::encryption::Encryptor;
use super::multipart::{self, MultipartConfig, MultipartParams};
use super::types::{
    ByteSource, CloudCredentials, EncryptedFileMetadata, LocationType, MaterialDescription,
    PreparedUpload, StageInfo, StageInfoRefreshError, StageInfoRefresher, TransferCtx,
    UploadStatus,
};
use crate::apis::operation_ctx::{CleanupScope, with_abort_on_unwind};
use crate::config::retry::RetryPolicy;
use crate::governor::{
    AcquireError, AcquireWaitError, Deadline, RequestKind, RequestPermit, TransferOp,
};
use crate::refresh::{Refresher, execute_with_refresh};
use crate::tls::aws_http_client::AwsSdkReqwestClient;
use crate::utils::sync::MutexRecoverExt;
use bytes::Bytes;
use futures::StreamExt as _;
use futures::TryStreamExt as _;
use http_body::Frame;
use http_body_util::StreamBody;
use snafu::{IntoError, Location, ResultExt, Snafu};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::marker::PhantomData;
use std::ops::ControlFlow;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use tokio_stream::wrappers::ReceiverStream;

// AWS SDK imports
use aws_config::{BehaviorVersion, Region, SdkConfig};
use aws_credential_types::Credentials;
use aws_lc_rs::digest;
use aws_sdk_s3::config::RequestChecksumCalculation;
use aws_sdk_s3::config::retry::RetryConfig as AwsRetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig as AwsTimeoutConfig;
use aws_sdk_s3::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_s3::types::BucketAccelerateStatus;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use aws_sdk_s3::{Client as S3Client, primitives::ByteStream};
use aws_smithy_types::body::SdkBody;

const SNOWFLAKE_UPLOAD_PROVIDER: &str = "snowflake-upload";
const SNOWFLAKE_DOWNLOAD_PROVIDER: &str = "snowflake-download";
const CONTENT_TYPE_OCTET_STREAM: &str = "application/octet-stream";

/// S3 object metadata key holding the local SHA-256 digest computed at
/// upload time. Written by `put_object` / `s3_create_multipart_upload` and
/// read back by `probe_remote_object` for the opt-in content-match skip.
/// Mirrors Azure's `x-ms-meta-sfcdigest` (see `AZURE_META_SFC_DIGEST`).
const S3_META_SFC_DIGEST: &str = "sfc-digest";

/// S3 Transfer Acceleration global endpoint. AWS routes the request to the
/// nearest edge location, which then forwards over the AWS backbone.
const S3_ACCELERATE_ENDPOINT: &str = "https://s3-accelerate.amazonaws.com";

/// Bucket-name prefix Snowflake uses for internal (managed) stages. These
/// never have transfer acceleration configured, so we skip the probe to
/// avoid an extra HTTP call and a possible 403 against limited stage creds.
const INTERNAL_STAGE_BUCKET_PREFIX: &str = "sfc-";

/// Per-attempt HTTP timeout applied to every S3 SDK operation.
///
/// Matches the Azure/GCS transfer timeout (300s). The retry budget
/// (`max_elapsed` in `s3_retry_policy`) must exceed this so at least one
/// full attempt can complete.
const REQUEST_TIMEOUT_SECS: u64 = 300;
/// Conditional conflicts replay an entire object write, so keep this budget
/// separate from (and much smaller than) the SDK's per-request attempt count.
/// Counts total write attempts, so the default permits one replay.
const MAX_CONDITIONAL_CONFLICT_ATTEMPTS: u32 = 2;

/// Which S3 protocol publishes the prepared object.
#[derive(Clone, Copy)]
enum S3WriteProtocol {
    PutObject,
    Multipart { body_len: u64 },
}

/// Result of one conditional write attempt. Multipart Create succeeds
/// separately from parts so the file permit can drop before part acquires.
enum S3WriteOutcome {
    Done(UploadStatus),
    MultipartStarted { upload_id: String, body_len: u64 },
}

/// One conditional S3 object write, including the inputs that must be replayed
/// together after `ConditionalRequestConflict`.
///
/// Retry layering is deliberate:
/// - the AWS SDK retries transient failures within each individual request;
/// - [`execute_with_conflict_retry`](Self::execute_with_conflict_retry) replays
///   the object write after ambiguous HTTP 409 conflicts (and therefore
///   restarts the full multipart lifecycle);
/// - [`run_s3_with_sts_refresh`] remains outside this operation and recreates
///   the client/probe/write attempt after an expired credential on
///   `PutObject` / `CreateMultipartUpload`, which restarts the conflict count
///   with a fresh [`S3ConflictRetryBudget`]. The shared transfer deadline, not
///   the attempt count, is what bounds that product. Part and complete expiry
///   retry in place against the same `upload_id`.
struct S3ConditionalWrite<'a> {
    prepared: &'a PreparedUpload,
    client: &'a S3Client,
    client_cache: &'a BatchS3ClientCache,
    stage_info: &'a StageInfo,
    key: &'a str,
    overwrite: bool,
    cleanup: Option<&'a CleanupScope>,
    multipart: MultipartParams,
    protocol: S3WriteProtocol,
    refresher: Option<&'a dyn StageInfoRefresher>,
    policy: &'a RetryPolicy,
    http_client: Option<&'a AwsSdkReqwestClient>,
    transfer: &'a TransferOp,
}

/// Attempt/backoff state for replaying ambiguous S3 conditional conflicts.
///
/// The deadline starts at the beginning of the overall transfer, not when the
/// first 409 arrives, so this layer consumes the same `max_elapsed` budget as
/// the HEAD and initial write. That sharing is what makes the replay cost-aware
/// without a size-specific cap: an upload large enough to have already spent
/// the budget cannot start a replay, while a small object that conflicts early
/// still gets one. The arithmetic is intentionally isolated for eventual
/// consolidation under SNOW-3780594.
struct S3ConflictRetryBudget<'a> {
    policy: &'a RetryPolicy,
    transfer_started: Instant,
    attempts: u32,
    next_delay_ms: f64,
}

impl<'a> S3ConflictRetryBudget<'a> {
    fn new(policy: &'a RetryPolicy, transfer_started: Instant) -> Self {
        Self {
            policy,
            transfer_started,
            attempts: 0,
            next_delay_ms: policy.backoff.base.as_millis() as f64,
        }
    }

    /// Charges the just-finished attempt to the budget and returns how long to
    /// wait before replaying it, or `None` once the attempt count or the
    /// transfer deadline is exhausted. Call once per observed conflict.
    fn delay_before_retry(&mut self) -> Option<Duration> {
        self.attempts += 1;
        if self.attempts >= MAX_CONDITIONAL_CONFLICT_ATTEMPTS {
            return None;
        }

        let delay = Duration::from_millis(self.next_delay_ms as u64);
        if let Some(total_budget) = self.policy.max_elapsed {
            let remaining = total_budget.checked_sub(self.transfer_started.elapsed())?;
            if delay >= remaining {
                return None;
            }
        }

        self.next_delay_ms = cloud_http::next_delay_ms(self.next_delay_ms, &self.policy.backoff);
        Some(delay)
    }
}

impl S3ConditionalWrite<'_> {
    async fn execute_once(
        &self,
        deadline: Deadline,
        file_permit: &RequestPermit,
    ) -> Result<S3WriteOutcome, S3AttemptError<UploadFileError>> {
        match self.protocol {
            S3WriteProtocol::PutObject => put_object(
                self.prepared.clone(),
                self.client,
                self.stage_info,
                self.key,
                self.overwrite,
                self.policy,
                deadline,
                file_permit,
            )
            .await
            .map(S3WriteOutcome::Done),
            S3WriteProtocol::Multipart { body_len } => {
                let upload_id = s3_create_multipart_upload(
                    self.prepared,
                    self.client,
                    self.stage_info,
                    self.key,
                    self.policy,
                    deadline,
                    file_permit,
                )
                .await?;
                Ok(S3WriteOutcome::MultipartStarted {
                    upload_id,
                    body_len,
                })
            }
        }
    }

    /// Replays the object write within the configured PUT/GET retry budget
    /// when AWS returns `ConditionalRequestConflict`. Parts and Complete stay
    /// inside this loop so a Complete 409 aborts and restarts from
    /// `CreateMultipartUpload`. The file permit is dropped after Create so
    /// parts can acquire; a Complete conflict re-acquires it for the next
    /// Create.
    async fn execute_with_conflict_retry(
        &self,
        transfer_started: Instant,
        deadline: Deadline,
        file_permit: &mut Option<RequestPermit>,
    ) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
        let mut budget = S3ConflictRetryBudget::new(self.policy, transfer_started);

        loop {
            let permit = take_or_acquire_file_permit(file_permit, self.transfer, deadline).await?;
            match self.execute_once(deadline, &permit).await {
                Ok(S3WriteOutcome::Done(status)) => {
                    *file_permit = Some(permit);
                    return Ok(status);
                }
                Ok(S3WriteOutcome::MultipartStarted {
                    upload_id,
                    body_len,
                }) => {
                    drop(permit);
                    let multipart_ctx = S3MultipartCtx {
                        client: self.client,
                        client_cache: self.client_cache,
                        stage_info: self.stage_info,
                        key: self.key,
                        overwrite: self.overwrite,
                        cleanup: self.cleanup,
                        refresher: self.refresher,
                        policy: self.policy,
                        http_client: self.http_client,
                        transfer: self.transfer,
                    };
                    match s3_multipart_upload(
                        multipart_ctx,
                        self.prepared.clone(),
                        body_len,
                        self.multipart,
                        upload_id,
                    )
                    .await
                    {
                        Ok(status) => return Ok(status),
                        Err(S3AttemptError::ConditionalConflict(error)) => {
                            self.retry_after_conflict(&mut budget, deadline, error)
                                .await?;
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(S3AttemptError::ConditionalConflict(error)) => {
                    *file_permit = Some(permit);
                    self.retry_after_conflict(&mut budget, deadline, error)
                        .await?;
                }
                Err(e) => {
                    *file_permit = Some(permit);
                    return Err(e);
                }
            }
        }
    }

    async fn retry_after_conflict(
        &self,
        budget: &mut S3ConflictRetryBudget<'_>,
        deadline: Deadline,
        error: UploadFileError,
    ) -> Result<(), S3AttemptError<UploadFileError>> {
        let Some(delay) = budget.delay_before_retry() else {
            // TODO(SNOW-4027883): HEAD the key before giving up and
            // report Skipped when an object is present. Losing a create
            // race honours overwrite=false, so it shouldn't surface as
            // an opaque upload failure.
            return Err(S3AttemptError::Other(error));
        };

        tracing::debug!(
            multipart = matches!(self.protocol, S3WriteProtocol::Multipart { .. }),
            attempt = budget.attempts,
            key = ?self.key,
            "S3 conditional request conflict; retrying the write"
        );
        cloud_http::sleep_within_deadline(deadline, delay, |elapsed, budget| {
            S3AttemptError::Other(upload_deadline_error(elapsed, budget))
        })
        .await
    }
}

/// Uploads a file to S3, skipping when a HEAD probe says either "the object
/// exists and overwrite is off" or "the object's content matches the local
/// digest and the caller opted into content-match skipping"
/// (`skip_upload_on_content_match`). HEAD is elided when neither skip branch
/// can fire (`overwrite=true` and `skip_upload_on_content_match=false`),
/// saving a round-trip — mirrors Azure's `upload_to_azure_or_skip`. The
/// actual skip decision is [`super::classify_pre_upload_skip`], shared with
/// the Azure path so the decision logic and its unit tests live in one
/// place.
///
/// Files whose on-cloud size (ciphertext length for CSE, source length for SSE)
/// is at or above the multipart's multipart threshold take the multipart path
/// ([`s3_multipart_upload`]); smaller files take the single `PutObject` path.
/// The skip check gates both paths identically — a content-match hit skips
/// the upload regardless of which path would otherwise have run.
///
/// On AWS `ExpiredToken` the `refresher` (if any) is invoked to fetch fresh
/// STS credentials, which it writes into the shared `StageInfoCache`. A
/// `PutObject` or `CreateMultipartUpload` expiry retries the whole attempt
/// with a new client. An `UploadPart` or `CompleteMultipartUpload` expiry
/// refreshes and retries only that request against the same `upload_id`.
/// The refresher is responsible for coalescing rapid-fire calls (the
/// production implementation caches a successful refresh for 10 minutes,
/// matching ODBC's `m_lastRefreshTokenSec` gate). The refreshed credentials
/// are visible to other files in the batch via the shared cache — no
/// return-value plumbing required.
///
/// S3 callers only project `creds` out of `StageInfoSnapshot`; the GCS-only
/// `presigned_url` / `presigned_urls` fields are ignored here.
///
/// When `refresher` is `Some`, the retry loop is driven by
/// [`crate::refresh::execute_with_refresh`] via the [`S3StsRefresher`]
/// implementation in this module.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_to_s3_or_skip(
    prepared: PreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    base_policy: &RetryPolicy,
    multipart: MultipartParams,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<UploadStatus, UploadFileError> {
    let deadline = Deadline::from_budget(base_policy.max_elapsed);
    let file_permit = deadline
        .acquire(transfer, RequestKind::WholeObjectPut)
        .await?;
    upload_to_s3_or_skip_admitted(
        prepared,
        stage_info,
        filename,
        overwrite,
        skip_upload_on_content_match,
        base_policy,
        multipart,
        tx,
        transfer,
        deadline,
        file_permit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_to_s3_or_skip_admitted(
    prepared: PreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    base_policy: &RetryPolicy,
    multipart: MultipartParams,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<UploadStatus, UploadFileError> {
    let transfer_started = Instant::now();
    let s3_key = format!("{}{filename}", stage_info.key_prefix);
    let policy = s3_retry_policy(base_policy);

    // The on-cloud byte count (ciphertext length for CSE, source length for
    // SSE) decides single-PUT vs multipart. Computed once, outside the
    // per-attempt closure, so a stat isn't re-run on every retry.
    let body_len = multipart::upload_body_len(&prepared).await.map_err(|e| {
        upload_file_error::SourceOpenSnafu {
            detail: e.to_string(),
        }
        .build()
    })?;
    // `>=` matches the Python connector boundary (`upload_size >= threshold`).
    let use_multipart = multipart.should_chunk(body_len);

    // HEAD checks existence (`!overwrite`) or fetches the remote digest for the
    // opt-in content-match skip; elided otherwise so the common `overwrite=true`,
    // no-skip path saves a round-trip. The predicate is shared so every cloud's
    // "when to probe" stays coupled to the classifier — see `super::head_needed`.
    let head_needed = super::head_needed(overwrite, skip_upload_on_content_match);
    let local_s3_client_cache = BatchS3ClientCache::new();
    let s3_client_cache = tx.s3_client_cache.unwrap_or(&local_s3_client_cache);
    let file_permit_slot = Mutex::new(Some(file_permit));

    let attempt = |creds: CloudCredentials| {
        let prepared = prepared.clone();
        let stage_info = with_creds(stage_info, creds);
        let s3_key = s3_key.clone();
        let policy = policy.clone();
        let transfer = transfer.clone();
        let slot = &file_permit_slot;
        async move {
            let slot_guard = FilePermitSlot::from_slot(slot, &transfer, deadline).await?;
            let head = async {
                let permit = slot_guard.permit();
                let s3_client = resolve_s3_client(
                    Some(s3_client_cache),
                    &stage_info,
                    SNOWFLAKE_UPLOAD_PROVIDER,
                    &policy,
                    tx.http_client.and_then(cloud_http::StorageHttpClient::s3),
                    deadline,
                    permit,
                )
                .await
                .map_err(|e| S3AttemptError::Other(UploadFileError::from(e)))?;

                let remote = if head_needed {
                    probe_remote_object(
                        &s3_client,
                        &stage_info,
                        &s3_key,
                        overwrite,
                        &policy,
                        deadline,
                        permit,
                    )
                    .await
                    .map_err(S3AttemptError::Other)?
                } else {
                    None
                };

                let remote_head = match &remote {
                    Some(h) => super::RemoteHead::Present {
                        digest: h.digest.as_deref(),
                    },
                    None => super::RemoteHead::Absent,
                };
                if let Some(status) = super::skip_upload_decision(
                    LocationType::S3,
                    overwrite,
                    skip_upload_on_content_match,
                    &remote_head,
                    &prepared.digest,
                    &s3_key,
                ) {
                    return Ok(ControlFlow::Break(status));
                }

                let protocol = if use_multipart {
                    S3WriteProtocol::Multipart { body_len }
                } else {
                    S3WriteProtocol::PutObject
                };
                Ok(ControlFlow::Continue((s3_client, protocol)))
            }
            .await;

            let mut write = slot_guard.into_write();
            match head {
                Ok(ControlFlow::Break(status)) => Ok(status),
                Err(e) => Err(e),
                Ok(ControlFlow::Continue((s3_client, protocol))) => {
                    S3ConditionalWrite {
                        prepared: &prepared,
                        client: &s3_client,
                        client_cache: s3_client_cache,
                        stage_info: &stage_info,
                        key: &s3_key,
                        overwrite,
                        cleanup: tx.cleanup,
                        multipart,
                        protocol,
                        refresher: tx.refresher,
                        policy: &policy,
                        http_client: tx.http_client.and_then(cloud_http::StorageHttpClient::s3),
                        transfer: &transfer,
                    }
                    .execute_with_conflict_retry(transfer_started, deadline, write.held())
                    .await
                }
            }
        }
    };

    run_s3_with_sts_refresh(
        tx.refresher,
        &stage_info.creds,
        |e| upload_file_error::StageInfoRefreshSnafu.into_error(e),
        |aws_err| upload_file_error::S3UploadSnafu.into_error(aws_err),
        attempt,
    )
    .await
}

/// Internal error type for one attempt of an S3 operation. `StsExpired`
/// triggers credential refresh; `ConditionalConflict` retries the conditional
/// write (restarting multipart from CreateMultipartUpload); everything else
/// lives in `Other`. These control-flow signals remain internal.
#[derive(Debug)]
enum S3AttemptError<E> {
    StsExpired(Box<aws_sdk_s3::Error>),
    ConditionalConflict(E),
    Other(E),
}

/// Recovers a file-level permit for Create/PutObject, acquiring a new one when
/// the previous unit dropped it (multipart parts) or an STS retry re-enters
/// with an empty slot.
async fn take_or_acquire_file_permit(
    held: &mut Option<RequestPermit>,
    transfer: &TransferOp,
    deadline: Deadline,
) -> Result<RequestPermit, S3AttemptError<UploadFileError>> {
    match held.take() {
        Some(permit) => Ok(permit),
        None => deadline
            .acquire(transfer, RequestKind::WholeObjectPut)
            .await
            .map_err(UploadFileError::from)
            .map_err(S3AttemptError::Other),
    }
}

/// Holds the file permit through HEAD / client resolution. Convert with
/// [`Self::into_write`] so skip, error, and write-complete share one put-back.
#[must_use = "convert with into_write so Drop restores the STS-retry slot"]
struct FilePermitSlot<'a> {
    slot: &'a Mutex<Option<RequestPermit>>,
    permit: RequestPermit,
}

impl<'a> FilePermitSlot<'a> {
    async fn from_slot(
        slot: &'a Mutex<Option<RequestPermit>>,
        transfer: &TransferOp,
        deadline: Deadline,
    ) -> Result<Self, S3AttemptError<UploadFileError>> {
        let mut held = slot.lock_recover().take();
        let permit = take_or_acquire_file_permit(&mut held, transfer, deadline).await?;
        Ok(Self { slot, permit })
    }

    fn permit(&self) -> &RequestPermit {
        &self.permit
    }

    fn into_write(self) -> FilePermitWrite<'a> {
        FilePermitWrite {
            slot: self.slot,
            permit: Some(self.permit),
        }
    }
}

/// Write-phase owner of the file permit. Drop is the only put-back into the
/// STS-retry slot; skip and error paths drop with the permit still held.
struct FilePermitWrite<'a> {
    slot: &'a Mutex<Option<RequestPermit>>,
    permit: Option<RequestPermit>,
}

impl FilePermitWrite<'_> {
    fn held(&mut self) -> &mut Option<RequestPermit> {
        &mut self.permit
    }
}

impl Drop for FilePermitWrite<'_> {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take() {
            *self.slot.lock_recover() = Some(permit);
        }
    }
}

/// S3 STS implementation of the generic [`Refresher`] trait. Drives the
/// retry loop in `execute_with_refresh` by reading credentials from a
/// `StageInfoRefresher`'s shared cache and asking it to rotate when the
/// AWS SDK reports `ExpiredToken`.
///
/// `map_refresh_err` keeps snafu's source-location stamping at the call
/// site: each operation translates `StageInfoRefreshError` into its own
/// error variant locally rather than via a blanket
/// `From<StageInfoRefreshError>` impl on `UploadFileError` /
/// `DownloadFileError`, which would lose location info.
struct S3StsRefresher<'a, E, W> {
    refresher: &'a dyn StageInfoRefresher,
    map_refresh_err: W,
    observed: Instant,
    _marker: PhantomData<fn() -> E>,
}

impl<'a, E, W> S3StsRefresher<'a, E, W>
where
    W: Fn(StageInfoRefreshError) -> E,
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

impl<'a, E, W> Refresher<CloudCredentials, S3AttemptError<E>> for S3StsRefresher<'a, E, W>
where
    E: Send,
    W: Fn(StageInfoRefreshError) -> E + Send,
{
    fn current(
        &mut self,
    ) -> crate::refresh::RefreshFuture<'_, Result<CloudCredentials, S3AttemptError<E>>> {
        // S3 only cares about creds — project them out of the broader snapshot.
        let creds = self.refresher.cache().snapshot().creds;
        Box::pin(async move { Ok(creds) })
    }

    fn should_refresh(&self, err: &S3AttemptError<E>) -> bool {
        matches!(err, S3AttemptError::StsExpired(_))
    }

    fn refresh(&mut self) -> crate::refresh::RefreshFuture<'_, Result<bool, S3AttemptError<E>>> {
        Box::pin(async move {
            tracing::info!("S3 hit ExpiredToken; refreshing stage credentials");
            let new_gen = self
                .refresher
                .refresh(self.observed)
                .await
                .map_err(|e| S3AttemptError::Other((self.map_refresh_err)(e)))?;
            let advanced = new_gen > self.observed;
            self.observed = new_gen;
            Ok(advanced)
        })
    }
}

async fn execute_s3_with_sts_refresh<F, Fut, T, E>(
    refresher: Option<&dyn StageInfoRefresher>,
    initial_creds: &CloudCredentials,
    map_refresh_err: impl Fn(StageInfoRefreshError) -> E + Send,
    attempt: F,
) -> Result<T, S3AttemptError<E>>
where
    F: Fn(CloudCredentials) -> Fut,
    Fut: Future<Output = Result<T, S3AttemptError<E>>>,
    E: Send,
{
    match refresher {
        Some(r) => {
            let mut sts_refresher = S3StsRefresher::new(r, map_refresh_err);
            execute_with_refresh(&mut sts_refresher, attempt).await
        }
        None => attempt(initial_creds.clone()).await,
    }
}

/// Runs `attempt` once (no refresher) or in a refresh-retry loop (with
/// refresher), folding `S3AttemptError<E>` back to `E` at the boundary so
/// callers see a uniform error type. With no refresher, an `StsExpired`
/// outcome surfaces as the caller-supplied AWS error path — same shape as
/// any other S3 PUT/GET error.
///
/// `map_refresh_err` / `map_sts_err` keep the call sites' snafu
/// instrumentation at the boundary so source locations land on the
/// operation's own error variants rather than on this helper.
async fn run_s3_with_sts_refresh<F, Fut, T, E>(
    refresher: Option<&dyn StageInfoRefresher>,
    initial_creds: &CloudCredentials,
    map_refresh_err: impl Fn(StageInfoRefreshError) -> E + Send,
    map_sts_err: impl FnOnce(aws_sdk_s3::Error) -> E,
    attempt: F,
) -> Result<T, E>
where
    F: Fn(CloudCredentials) -> Fut,
    Fut: Future<Output = Result<T, S3AttemptError<E>>>,
    E: Send,
{
    let outcome =
        execute_s3_with_sts_refresh(refresher, initial_creds, map_refresh_err, attempt).await;
    outcome.map_err(|e| match e {
        S3AttemptError::ConditionalConflict(err) | S3AttemptError::Other(err) => err,
        S3AttemptError::StsExpired(aws_err) => map_sts_err(*aws_err),
    })
}

/// Returns the AWS key id from S3 credentials, or None for non-S3 variants.
/// Used as the rotation marker in tests; a different key id implies a fresh
/// STS rotation from GS.
#[cfg(test)]
fn aws_key_id(creds: &CloudCredentials) -> Option<&str> {
    match creds {
        CloudCredentials::S3 { aws_key_id, .. } => Some(aws_key_id.reveal().as_str()),
        _ => None,
    }
}

/// Returns a copy of `stage_info` with `creds` replaced. Bucket/region/
/// key_prefix are immutable for the lifetime of one PUT/GET command.
fn with_creds(stage_info: &StageInfo, creds: CloudCredentials) -> StageInfo {
    let mut info = stage_info.clone();
    info.creds = creds;
    info
}

/// Subset of the S3 HEAD response consumed by the upload-or-skip path. Only
/// constructed when the object exists (200), so existence is carried by the
/// outer `Option` returned from [`probe_remote_object`] rather than a field —
/// the illegal "absent but has a digest" state is thus unrepresentable, the
/// invariant the shared [`super::RemoteHead`] enum forbids. `None` digest means
/// the object exists but has no parseable `sfc-digest` metadata ("cannot
/// compare"). Mirrors Azure's `RemoteBlobHeader`.
#[derive(Debug, Clone)]
struct S3RemoteObject {
    digest: Option<String>,
}

/// Probes `s3_key` with HEAD, feeding both the `!overwrite` existence check
/// and the opt-in content-match skip from a single request. Returns:
///
/// - `Ok(Some(header))` on 200 — the object exists. `header.digest` is the
///   [`S3_META_SFC_DIGEST`] object-metadata value, or `None` if the header is
///   absent (e.g. the object was written by a tool that doesn't set
///   Snowflake's custom metadata).
/// - `Ok(None)` on 404 — the object does not exist, safe to upload.
/// - On 403 Forbidden (temporary credentials that allow PUT but not HEAD) the
///   behavior depends on `overwrite`:
///   - `overwrite == false`: fail CLOSED (`Err`). Existence can't be verified,
///     and assuming absence would let the subsequent PUT silently clobber bytes
///     the caller asked to preserve. This matches Azure's
///     `send_head_to_azure_blob` and legacy Python S3
///     (`SnowflakeS3RestClient.get_file_header`, which raises on any
///     non-200/404) — resolving the prior UD-specific divergence.
///   - `overwrite == true`: fail OPEN (`Ok(None)`). Here the HEAD only feeds
///     the opt-in content-match skip; a missed skip is bandwidth waste, not
///     data loss, and the PUT is allowed to overwrite anyway. Python has no
///     overwrite-true HEAD path to mirror, so this follows Azure.
/// - `Err` on any other outcome (5xx after retry exhaustion, transport
///   error, etc.).
async fn probe_remote_object(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    overwrite: bool,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<Option<S3RemoteObject>, UploadFileError> {
    tracing::debug!(
        method = "HEAD",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        "S3 probe_remote_object"
    );
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        upload_deadline_error,
        |_remaining_policy| async move {
            Ok::<_, UploadFileError>(
                s3_client
                    .head_object()
                    .bucket(stage_info.bucket.clone())
                    .key(s3_key)
                    .send()
                    .await,
            )
        },
    )
    .await?;
    match send_result {
        Ok(out) => {
            tracing::debug!(
                status = 200,
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 probe_remote_object: object exists"
            );
            let digest = out
                .metadata()
                .and_then(|m| m.get(S3_META_SFC_DIGEST))
                .cloned();
            Ok(Some(S3RemoteObject { digest }))
        }
        Err(SdkError::ServiceError(err)) if err.err().is_not_found() => {
            tracing::debug!(
                status = 404,
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 probe_remote_object: object not found"
            );
            Ok(None)
        }
        Err(SdkError::ServiceError(err)) if err.raw().status().as_u16() == 403 => {
            if overwrite {
                // Content-match skip only: a missed optimization is not data
                // loss, and the PUT may clobber anyway. Fail OPEN.
                tracing::warn!(
                    status = 403,
                    bucket = %stage_info.bucket,
                    key = ?s3_key,
                    "S3 probe_remote_object: access denied on content-match probe, proceeding with upload"
                );
                Ok(None)
            } else {
                // Mandatory existence check: assuming absence would silently
                // clobber preserve-requested bytes. Fail CLOSED (matches Azure +
                // legacy Python).
                tracing::warn!(
                    status = 403,
                    bucket = %stage_info.bucket,
                    key = ?s3_key,
                    "S3 probe_remote_object: access denied verifying existence under OVERWRITE=FALSE; failing closed"
                );
                Err(aws_sdk_s3::Error::from(SdkError::ServiceError(err)))
                    .context(upload_file_error::S3HeadSnafu)
            }
        }
        Err(e) => {
            let err = aws_sdk_s3::Error::from(e);
            // Log only the foreign error's type at WARN — its Display can embed
            // sensitive identifiers; the full message goes to DEBUG.
            tracing::warn!(
                error_type = std::any::type_name_of_val(&err),
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 probe_remote_object: HEAD failed after retries"
            );
            tracing::debug!(
                error = %err,
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 probe_remote_object: HEAD failure detail"
            );
            Err(err).context(upload_file_error::S3HeadSnafu)
        }
    }
}

/// Returns `true` only when S3 surfaced HTTP 400 + `<Code>ExpiredToken</Code>`.
/// Other codes (InvalidToken, AccessDenied, 403, 5xx, throttling) return false
/// so they stay on the normal error path. Matches the Python / ODBC detector.
fn is_expired_token_error(err: &aws_sdk_s3::Error) -> bool {
    err.code() == Some("ExpiredToken")
}

/// Provider error codes that mean an atomic conditional write lost a race.
///
/// AWS S3 uses `PreconditionFailed` (HTTP 412) when the object exists. Some
/// S3-compatible endpoints report the same object-exists outcome as
/// `ObjectAlreadyExists` (HTTP 409).
///
/// Those statuses are context, not the test: classification must stay on the
/// error code, because `CompleteMultipartUpload` can report a failure inside an
/// HTTP 200 response body. The SDK turns that into a service error, so the code
/// is present, but a status-based check would read it as a successful commit.
///
/// `ConditionalRequestConflict` is intentionally not included: AWS documents
/// that outcome as requiring a retry (or a complete multipart restart), and it
/// does not prove that an object remains at the key.
fn is_object_exists_precondition_error(err: &aws_sdk_s3::Error) -> bool {
    matches!(
        err.code(),
        Some("PreconditionFailed" | "ObjectAlreadyExists")
    )
}

/// Whether AWS requires replaying the conditional write because another
/// operation conflicted without proving that the target currently exists.
///
/// `NoSuchUpload` deliberately remains a normal error: an external actor
/// deleting our private upload ID is unlikely, while automatically restarting
/// would hide a local upload-ID lifecycle bug or reuse-after-abort.
///
/// Matches on the error code for the same reason as
/// [`is_object_exists_precondition_error`].
fn is_conditional_request_conflict(err: &aws_sdk_s3::Error) -> bool {
    err.code() == Some("ConditionalRequestConflict")
}

/// S3 conditional-create header value for the requested overwrite policy.
///
/// Both `PutObject` and `CompleteMultipartUpload` use this helper so the two
/// object-publication paths cannot drift.
fn if_none_match_for_write(overwrite: bool) -> Option<String> {
    (!overwrite).then(|| "*".to_string())
}

pin_project_lite::pin_project! {
    /// Wraps a streaming body to advertise an exact `Content-Length` for CSE
    /// uploads whose ciphertext length is known analytically
    /// (`Encryptor::cipher_len`). File-path SSE uploads use the SDK's
    /// `ByteStream::read_from`, which reports length from disk metadata.
    struct SizedBody<B> {
        #[pin]
        inner: B,
        len: u64,
    }
}

impl<B> http_body::Body for SizedBody<B>
where
    B: http_body::Body<Data = Bytes>,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        self.project().inner.poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.len)
    }
}

/// Builds a retryable S3 upload body that lazily AES-CBC-encrypts `source`
/// (see `EncryptingReader`); ciphertext is never materialized. Wrapped in
/// [`SdkBody::retryable`] so the SDK's internal retries can replay the body —
/// re-encryption with the fixed key+IV is deterministic, so the advertised
/// `Content-Length` (`SizedBody`) and `sfc-digest` stay valid.
fn encrypting_byte_stream(source: ByteSource, encryptor: Encryptor) -> ByteStream {
    let len = encryptor.cipher_len() as u64;
    let body = SdkBody::retryable(move || {
        // Defer `source.open()` into the encrypting stream's `spawn_blocking`
        // task so the open() syscall runs on the blocking pool, not the tokio
        // runtime thread — a slow or hung open on a networked FS (NFS/EBS, in
        // scope for CSE) must not stall a runtime worker. `SdkBody::retryable`
        // takes a sync `Fn`, so the async-open approach used for GCS/Azure can't
        // apply here; instead the open runs as the first step inside the task,
        // and an open failure surfaces as the stream's first (error) frame —
        // before any body bytes — so the SDK fails this attempt cleanly and
        // retries per policy. `source`/`encryptor` are re-cloned per retry so
        // each rebuilt body re-opens and re-encrypts deterministically.
        let source = source.clone();
        let encryptor = encryptor.clone();
        let stream = cloud_http::encrypting_body_stream(move || source.open(), encryptor)
            .map_ok(Frame::data);
        SdkBody::from_body_1_x(SizedBody {
            inner: StreamBody::new(stream),
            len,
        })
    });
    ByteStream::new(body)
}

/// Issues the S3 `PutObject` call and folds `ExpiredToken` into the
/// `S3AttemptError::StsExpired` arm so the generic refresh helper can catch it.
#[allow(clippy::too_many_arguments)]
async fn put_object(
    prepared: PreparedUpload,
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    overwrite: bool,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
    // CSE params (cloud metadata + encryptor) are both present or both absent.
    let (encryption_metadata, encryptor) = prepared.cse.map(|c| (c.metadata, c.encryptor)).unzip();

    // Ciphertext length for CSE (analytic), so `content_length` can be set
    // before the streaming body is read.
    let content_length = encryptor.as_ref().map(|e| e.cipher_len());

    // `prepared` is held until this fn returns, so a gzip-tempfile guard inside
    // `prepared.source` outlives the SDK send (and its internal retries).
    let body = match (prepared.source.byte_source(), encryptor) {
        // CSE: lazy AES-CBC encrypting stream, retryable so SDK-internal retries
        // can replay the body (re-encryption is deterministic).
        (source, Some(encryptor)) => encrypting_byte_stream(source, encryptor),
        // SSE Path: hand the SDK the file directly (FsBuilder is retryable).
        (ByteSource::Path(ref path), None) => ByteStream::read_from()
            .path(path)
            .build()
            .await
            .map_err(|e| {
                S3AttemptError::Other(
                    upload_file_error::SourceOpenSnafu {
                        detail: e.to_string(),
                    }
                    .build(),
                )
            })?,
        // SSE in-memory (small / passthrough payloads).
        (ByteSource::Bytes(bytes), None) => ByteStream::from(bytes),
    };

    let mut put_object_request = s3_client
        .put_object()
        .bucket(stage_info.bucket.clone())
        .key(s3_key)
        .body(body)
        .set_content_length(content_length)
        .content_type(CONTENT_TYPE_OCTET_STREAM)
        .metadata(S3_META_SFC_DIGEST, &prepared.digest)
        .set_if_none_match(if_none_match_for_write(overwrite));

    if let Some(ref enc_meta) = encryption_metadata {
        let mat_desc = serde_json::to_string(&enc_meta.material_desc)
            .context(upload_file_error::SerializationSnafu)
            .map_err(S3AttemptError::Other)?;
        put_object_request = put_object_request
            .metadata("x-amz-iv", &enc_meta.iv)
            .metadata("x-amz-key", &enc_meta.encrypted_key)
            .metadata("x-amz-matdesc", mat_desc);
    }

    // NB: do NOT `{:?}` the whole request — its `.body(ByteStream)` Debug-
    // expands the full file payload (~12 MB/file). When an in-band telemetry
    // exporter is attached, that string is captured per file and accumulated
    // into the telemetry payload, which then OOMs serializing a multi-GB JSON
    // blob on a multi-file PUT (SNOW-3240509-adjacent; perf 12mx100 exit 137).
    // Log only safe metadata.
    tracing::trace!(bucket = %stage_info.bucket, key = ?s3_key, "Sending S3 PutObject request");
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(upload_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<UploadFileError>>(
                put_object_request
                    .customize()
                    .disable_payload_signing()
                    .send()
                    .await,
            )
        },
    )
    .await?;
    match send_result {
        Ok(res) => {
            tracing::debug!("S3 upload result: {:?}", res);
            Ok(UploadStatus::Uploaded)
        }
        Err(sdk_err) => {
            let aws_err = aws_sdk_s3::Error::from(sdk_err);
            if is_expired_token_error(&aws_err) {
                tracing::warn!("S3 upload failed with ExpiredToken");
                Err(S3AttemptError::StsExpired(Box::new(aws_err)))
            } else if !overwrite && is_object_exists_precondition_error(&aws_err) {
                tracing::info!(
                    code = aws_err.code(),
                    key = ?s3_key,
                    "S3 conditional PutObject lost a create race; treating as Skipped"
                );
                Ok(UploadStatus::Skipped)
            } else if !overwrite && is_conditional_request_conflict(&aws_err) {
                Err(S3AttemptError::ConditionalConflict(
                    upload_file_error::S3UploadSnafu.into_error(aws_err),
                ))
            } else {
                Err(S3AttemptError::Other(
                    upload_file_error::S3UploadSnafu.into_error(aws_err),
                ))
            }
        }
    }
}

/// Shared context for every part + complete request in one multipart upload
/// (create-time client, batch client cache, stage, key, conditional-create
/// flag, cancellation cleanup, STS refresher, retry policy, shared HTTP
/// client). All borrows → `Copy`, so concurrent part futures share one
/// coordinator; bundled to avoid `too_many_arguments`.
#[derive(Clone, Copy)]
struct S3MultipartCtx<'a> {
    #[allow(dead_code)]
    client: &'a S3Client,
    client_cache: &'a BatchS3ClientCache,
    stage_info: &'a StageInfo,
    key: &'a str,
    overwrite: bool,
    cleanup: Option<&'a CleanupScope>,
    refresher: Option<&'a dyn StageInfoRefresher>,
    policy: &'a RetryPolicy,
    http_client: Option<&'a AwsSdkReqwestClient>,
    transfer: &'a TransferOp,
}

/// Uploads `prepared` to S3 with the multipart protocol:
/// `CreateMultipartUpload` → parallel `UploadPart` ×N → `CompleteMultipartUpload`.
///
/// **Abort discipline:** once the upload is created, *any* subsequent failure
/// (a part upload, the completion call, or a read error from the source) aborts
/// the multipart upload before the error propagates, so partially-uploaded
/// parts don't linger as billable orphans. A recovered part or complete expiry
/// is not a failure, so it does not abort. This is the fix for the
/// libsnowflakeclient `// TODO abort existing upload` gap. An abort that itself
/// fails is logged but never masks the original error. Encryption metadata is
/// attached to `CreateMultipartUpload` only — the S3 API rejects per-object
/// metadata on `UploadPart`, matching the Python/JDBC/ODBC connectors.
///
/// Cancellation is covered by the same abort: a cancelled upload is dropped rather
/// than returning `Err`, so `with_abort_on_unwind` registers the abort for that path
/// as well as running it on `Err`. One closure covers both, so a failure path added
/// here cannot leave the upload un-aborted.
#[allow(clippy::too_many_arguments)]
async fn s3_multipart_upload(
    multipart_ctx: S3MultipartCtx<'_>,
    prepared: PreparedUpload,
    body_len: u64,
    multipart: MultipartParams,
    upload_id: String,
) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
    let chunk_size =
        multipart::upload_part_size(body_len, multipart.upload_part_size, &MultipartConfig::S3)
            .context(upload_file_error::FileTooLargeSnafu)
            .map_err(S3AttemptError::Other)?;
    let concurrency = multipart.concurrency;

    tracing::debug!(
        "S3 multipart upload started: key={:?} upload_id={upload_id:?} \
         body_len={body_len} chunk_size={chunk_size} concurrency={concurrency}",
        multipart_ctx.key
    );

    // Parts are admitted before they are read so local I/O cannot run ahead
    // of the command budget. `prepared.source`'s gzip-tempfile guard (if any)
    // is moved into the part-reader's `ByteSource`.
    let source = prepared.source.byte_source();
    let encryptor = prepared.cse.map(|c| c.encryptor);
    let parts_rx = multipart::spawn_admitted_parts(
        source,
        encryptor,
        chunk_size as usize,
        multipart_ctx.transfer.clone(),
        multipart_ctx.policy.max_elapsed,
        RequestKind::UploadPart,
    );

    // Built here, not before `CreateMultipartUpload`: until it returns there is no
    // `upload_id` to abort. Re-signs from the credential cache so a leftover
    // expiry does not abort with a dead token.
    let abort = std::sync::Arc::new({
        let client_cache = multipart_ctx.client_cache.clone();
        let info = multipart_ctx.stage_info.clone();
        let key = multipart_ctx.key.to_string();
        let id = upload_id.clone();
        let creds_cache = multipart_ctx.refresher.map(|r| r.cache().clone());
        let policy = multipart_ctx.policy.clone();
        let shared = multipart_ctx.http_client.cloned();
        let transfer = multipart_ctx.transfer.clone();
        move || {
            let client_cache = client_cache.clone();
            let info = info.clone();
            let key = key.clone();
            let id = id.clone();
            let creds_cache = creds_cache.clone();
            let policy = policy.clone();
            let shared = shared.clone();
            let transfer = transfer.clone();
            async move {
                let creds = creds_cache
                    .map(|cache| cache.snapshot().creds)
                    .unwrap_or_else(|| info.creds.clone());
                let abort_info = with_creds(&info, creds);
                match resolve_s3_client_unprobed(
                    Some(&client_cache),
                    &abort_info,
                    SNOWFLAKE_UPLOAD_PROVIDER,
                    &policy,
                    shared.as_ref(),
                )
                .await
                {
                    Ok(client) => {
                        s3_abort_multipart_upload(&client, &abort_info, &key, &id, &transfer).await
                    }
                    Err(error) => {
                        tracing::error!(
                            cause = std::any::type_name_of_val(&error),
                            key = ?key,
                            upload_id = ?id,
                            "Failed to resolve S3 client for AbortMultipartUpload"
                        );
                        tracing::debug!(
                            "Failed to resolve S3 client for AbortMultipartUpload: {error:?}"
                        );
                    }
                };
            }
        }
    });

    let abort_on_unwind = std::sync::Arc::clone(&abort);
    let outcome = with_abort_on_unwind(
        multipart_ctx.cleanup,
        move || (*abort_on_unwind)(),
        Box::pin(upload_parts_and_complete(
            multipart_ctx,
            &upload_id,
            parts_rx,
            multipart,
            multipart_ctx.policy,
        )),
    )
    .await;

    // `with_abort_on_unwind` covers cancellation and errors. A conditional
    // create that loses the publication race returns `Ok(Skipped)`, so abort
    // its staged parts explicitly as well.
    if matches!(outcome, Ok(UploadStatus::Skipped)) {
        (*abort)().await;
    }
    outcome
}

/// Issues `CreateMultipartUpload` with the file metadata (digest + CSE
/// headers), returning the upload id. Folds `ExpiredToken` into `StsExpired`.
async fn s3_create_multipart_upload(
    prepared: &PreparedUpload,
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<String, S3AttemptError<UploadFileError>> {
    let mut request = s3_client
        .create_multipart_upload()
        .bucket(stage_info.bucket.clone())
        .key(s3_key)
        .content_type(CONTENT_TYPE_OCTET_STREAM)
        .metadata(S3_META_SFC_DIGEST, &prepared.digest);

    if let Some(enc_meta) = prepared.cse.as_ref().map(|c| &c.metadata) {
        let mat_desc = serde_json::to_string(&enc_meta.material_desc)
            .context(upload_file_error::SerializationSnafu)
            .map_err(S3AttemptError::Other)?;
        request = request
            .metadata("x-amz-iv", &enc_meta.iv)
            .metadata("x-amz-key", &enc_meta.encrypted_key)
            .metadata("x-amz-matdesc", mat_desc);
    }

    tracing::debug!(
        method = "POST",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        "S3 CreateMultipartUpload"
    );
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(upload_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<UploadFileError>>(request.send().await)
        },
    )
    .await?;
    match send_result {
        Ok(out) => {
            tracing::debug!(bucket = %stage_info.bucket, key = ?s3_key, "S3 CreateMultipartUpload succeeded");
            out.upload_id().map(str::to_string).ok_or_else(|| {
                S3AttemptError::Other(
                    upload_file_error::S3MultipartCreateSnafu {
                        detail: "CreateMultipartUpload response had no upload id".to_string(),
                    }
                    .build(),
                )
            })
        }
        Err(sdk_err) => {
            tracing::warn!(
                cause = std::any::type_name_of_val(&sdk_err),
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 CreateMultipartUpload failed"
            );
            Err(map_s3_error(aws_sdk_s3::Error::from(sdk_err), |aws_err| {
                upload_file_error::S3MultipartCreateSnafu {
                    detail: aws_err.to_string(),
                }
                .build()
            }))
        }
    }
}

/// Drives the parallel `UploadPart` phase and, on success, commits with
/// `CompleteMultipartUpload`. Parts upload up to `concurrency` at a time via
/// `buffer_unordered`; the first failure short-circuits (the caller then
/// aborts). Completed parts are sorted by part number before the commit, since
/// `buffer_unordered` yields them out of order.
///
/// Each part and the commit run the existing STS-refresh loop, so an
/// `ExpiredToken` retries only that request against the same `upload_id`.
async fn upload_parts_and_complete(
    multipart_ctx: S3MultipartCtx<'_>,
    upload_id: &str,
    parts_rx: tokio::sync::mpsc::Receiver<
        Result<multipart::AdmittedUploadPart, multipart::PartProduceError>,
    >,
    multipart: MultipartParams,
    policy: &RetryPolicy,
) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
    let mut completed: Vec<CompletedPart> = ReceiverStream::new(parts_rx)
        .map(|produced| async move {
            let admitted = produced.map_err(|e| match e {
                multipart::PartProduceError::Io(e) => S3AttemptError::Other(
                    upload_file_error::SourceReadSnafu {
                        detail: e.to_string(),
                    }
                    .build(),
                ),
                multipart::PartProduceError::Acquire(source) => {
                    S3AttemptError::Other(UploadFileError::from(source))
                }
            })?;
            s3_upload_part_with_refresh(
                multipart_ctx,
                upload_id,
                admitted.part,
                policy,
                admitted.deadline,
                &admitted.permit,
            )
            .await
        })
        .buffer_unordered(multipart.concurrency)
        .try_collect()
        .await?;

    // A multipart upload with zero parts makes S3 reject CompleteMultipartUpload
    // with an opaque `MalformedXML`; surface a clear error instead. Unreachable on
    // the normal path (multipart requires `body_len >= threshold >= 1`) — this
    // guards a source truncated to 0 bytes between the size stat and the first read.
    if completed.is_empty() {
        return Err(S3AttemptError::Other(
            upload_file_error::SourceReadSnafu {
                detail: "no upload parts produced (source became empty before read)".to_string(),
            }
            .build(),
        ));
    }

    // S3 requires the completed-part list in ascending part-number order.
    completed.sort_by_key(|p| p.part_number());

    s3_complete_multipart_upload_with_refresh(multipart_ctx, upload_id, completed).await
}

async fn s3_client_from_creds(
    cache: &BatchS3ClientCache,
    stage_info: &StageInfo,
    creds: CloudCredentials,
    policy: &RetryPolicy,
    shared: Option<&AwsSdkReqwestClient>,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<S3Client, S3AttemptError<UploadFileError>> {
    resolve_s3_client(
        Some(cache),
        &with_creds(stage_info, creds),
        SNOWFLAKE_UPLOAD_PROVIDER,
        policy,
        shared,
        deadline,
        permit,
    )
    .await
    .map_err(|e| S3AttemptError::Other(UploadFileError::from(e)))
}

/// Uploads one part under the STS-refresh layer: an `ExpiredToken` rotates
/// credentials and retries just this part. No refresher → an expiry is
/// terminal. A leftover expiry is `Other` so the outer file loop does not
/// recreate the upload. `UploadPart` cannot produce HTTP 409, so
/// `ConditionalConflict` is not mapped here.
async fn s3_upload_part_with_refresh(
    multipart_ctx: S3MultipartCtx<'_>,
    upload_id: &str,
    part: multipart::UploadPart,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<CompletedPart, S3AttemptError<UploadFileError>> {
    let number = part.number;
    let body = part.body;
    let upload_id = upload_id.to_string();
    let policy = policy.clone();
    let outcome = execute_s3_with_sts_refresh(
        multipart_ctx.refresher,
        &multipart_ctx.stage_info.creds,
        |e| upload_file_error::StageInfoRefreshSnafu.into_error(e),
        move |creds| {
            let body = body.clone();
            let upload_id = upload_id.clone();
            let policy = policy.clone();
            async move {
                let client = s3_client_from_creds(
                    multipart_ctx.client_cache,
                    multipart_ctx.stage_info,
                    creds,
                    multipart_ctx.policy,
                    multipart_ctx.http_client,
                    deadline,
                    permit,
                )
                .await?;
                upload_one_part(
                    &client,
                    multipart_ctx.stage_info,
                    multipart_ctx.key,
                    &upload_id,
                    multipart::UploadPart { number, body },
                    &policy,
                    deadline,
                    permit,
                )
                .await
            }
        },
    )
    .await;
    match outcome {
        Err(S3AttemptError::StsExpired(aws_err)) => Err(S3AttemptError::Other(
            upload_file_error::S3UploadPartSnafu {
                part_number: number,
                detail: aws_err.to_string(),
            }
            .build(),
        )),
        other => other,
    }
}

/// Commits under the STS-refresh layer. Leftover `StsExpired` is `Other` so
/// the outer file loop does not recreate the upload; `ConditionalConflict` is
/// preserved so a 409 still restarts from `CreateMultipartUpload`.
async fn s3_complete_multipart_upload_with_refresh(
    multipart_ctx: S3MultipartCtx<'_>,
    upload_id: &str,
    completed: Vec<CompletedPart>,
) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
    let deadline = Deadline::from_budget(multipart_ctx.policy.max_elapsed);
    let permit = deadline
        .acquire(multipart_ctx.transfer, RequestKind::CompleteMultipart)
        .await
        .map_err(|e| S3AttemptError::Other(UploadFileError::from(e)))?;
    let permit_ref = &permit;
    let attempt = |creds: CloudCredentials| {
        let completed = completed.clone();
        let upload_id = upload_id.to_string();
        async move {
            let client = s3_client_from_creds(
                multipart_ctx.client_cache,
                multipart_ctx.stage_info,
                creds,
                multipart_ctx.policy,
                multipart_ctx.http_client,
                deadline,
                permit_ref,
            )
            .await?;
            s3_complete_multipart_upload(
                &client,
                multipart_ctx,
                &upload_id,
                completed,
                deadline,
                permit_ref,
            )
            .await
        }
    };
    let outcome = execute_s3_with_sts_refresh(
        multipart_ctx.refresher,
        &multipart_ctx.stage_info.creds,
        |e| upload_file_error::StageInfoRefreshSnafu.into_error(e),
        attempt,
    )
    .await;
    match outcome {
        Ok(status) => Ok(status),
        Err(S3AttemptError::StsExpired(aws_err)) => Err(S3AttemptError::Other(
            upload_file_error::S3MultipartCompleteSnafu {
                detail: aws_err.to_string(),
            }
            .build(),
        )),
        Err(other) => Err(other),
    }
}

/// Issues `CompleteMultipartUpload` over the staged parts. A conditional commit
/// that loses the publication race is `Ok(Skipped)`; the ambiguous HTTP 409 is
/// `ConditionalConflict`, which replays the whole write from
/// `CreateMultipartUpload`.
async fn s3_complete_multipart_upload(
    s3_client: &S3Client,
    multipart_ctx: S3MultipartCtx<'_>,
    upload_id: &str,
    completed: Vec<CompletedPart>,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<UploadStatus, S3AttemptError<UploadFileError>> {
    let stage_info = multipart_ctx.stage_info;
    let s3_key = multipart_ctx.key;
    let overwrite = multipart_ctx.overwrite;

    let completed_upload = CompletedMultipartUpload::builder()
        .set_parts(Some(completed))
        .build();

    tracing::debug!(
        method = "POST",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        upload_id = ?upload_id,
        "S3 CompleteMultipartUpload"
    );
    let send_result = cloud_http::run_within_deadline(
        multipart_ctx.policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(upload_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<UploadFileError>>(
                s3_client
                    .complete_multipart_upload()
                    .bucket(stage_info.bucket.clone())
                    .key(s3_key)
                    .upload_id(upload_id)
                    .multipart_upload(completed_upload)
                    .set_if_none_match(if_none_match_for_write(overwrite))
                    .send()
                    .await,
            )
        },
    )
    .await?;
    match send_result {
        Ok(res) => {
            tracing::debug!("S3 CompleteMultipartUpload succeeded: {:?}", res);
            Ok(UploadStatus::Uploaded)
        }
        Err(sdk_err) => {
            let aws_err = aws_sdk_s3::Error::from(sdk_err);
            if !overwrite && is_object_exists_precondition_error(&aws_err) {
                tracing::info!(
                    code = aws_err.code(),
                    key = ?s3_key,
                    "S3 conditional CompleteMultipartUpload lost a create race; treating as Skipped"
                );
                Ok(UploadStatus::Skipped)
            } else if !overwrite && is_conditional_request_conflict(&aws_err) {
                Err(S3AttemptError::ConditionalConflict(
                    upload_file_error::S3MultipartCompleteSnafu {
                        detail: aws_err.to_string(),
                    }
                    .build(),
                ))
            } else {
                Err(map_s3_error(aws_err, |aws_err| {
                    upload_file_error::S3MultipartCompleteSnafu {
                        detail: aws_err.to_string(),
                    }
                    .build()
                }))
            }
        }
    }
}

/// Uploads a single part and returns its `CompletedPart` (etag + number).
/// Per-part bodies carry no metadata and disable payload signing, mirroring
/// the single-PUT path and the reference connectors.
#[allow(clippy::too_many_arguments)]
async fn upload_one_part(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    upload_id: &str,
    part: multipart::UploadPart,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<CompletedPart, S3AttemptError<UploadFileError>> {
    let part_number = part.number;
    let content_length = part.body.len() as i64;
    let body = ByteStream::new(aws_smithy_types::body::SdkBody::from(part.body));

    tracing::debug!(
        method = "PUT",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        part_number,
        "S3 UploadPart"
    );
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(upload_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<UploadFileError>>(
                s3_client
                    .upload_part()
                    .bucket(stage_info.bucket.clone())
                    .key(s3_key)
                    .upload_id(upload_id)
                    .part_number(part_number)
                    .body(body)
                    .set_content_length(Some(content_length))
                    .customize()
                    .disable_payload_signing()
                    .send()
                    .await,
            )
        },
    )
    .await?;
    match send_result {
        Ok(out) => Ok(CompletedPart::builder()
            .set_e_tag(out.e_tag().map(str::to_string))
            .part_number(part_number)
            .build()),
        Err(sdk_err) => Err(map_s3_error(
            aws_sdk_s3::Error::from(sdk_err),
            move |aws_err| {
                upload_file_error::S3UploadPartSnafu {
                    part_number,
                    detail: aws_err.to_string(),
                }
                .build()
            },
        )),
    }
}

/// Best-effort `AbortMultipartUpload`. Logs (never returns) failures so the
/// original error that triggered the abort is the one that propagates.
async fn s3_abort_multipart_upload(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    upload_id: &str,
    transfer: &TransferOp,
) {
    let _permit = match transfer.acquire(RequestKind::AbortMultipart).await {
        Ok(permit) => permit,
        Err(source) => {
            tracing::warn!(
                key = ?s3_key,
                upload_id = ?upload_id,
                %source,
                "Skipping S3 AbortMultipartUpload after admission failure"
            );
            return;
        }
    };
    tracing::debug!(
        method = "DELETE",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        upload_id = ?upload_id,
        "S3 AbortMultipartUpload"
    );
    match s3_client
        .abort_multipart_upload()
        .bucket(stage_info.bucket.clone())
        .key(s3_key)
        .upload_id(upload_id)
        .send()
        .await
    {
        Ok(_) => {
            tracing::debug!("Aborted S3 multipart upload: key={s3_key:?} upload_id={upload_id:?}")
        }
        Err(e) => {
            tracing::error!(
                cause = std::any::type_name_of_val(&e),
                key = ?s3_key,
                upload_id = ?upload_id,
                "Failed to abort S3 multipart upload; \
                 orphaned parts may incur storage cost until a lifecycle rule reaps them"
            );
            tracing::debug!("S3 abort multipart upload failure detail: {e}");
        }
    }
}

/// Folds an AWS S3 error into an [`S3AttemptError`]: an expired STS token becomes
/// `StsExpired` (so the refresh loop rotates creds and retries), anything else is
/// wrapped by `wrap` into the caller's error type. Shared by the upload and
/// download paths.
fn map_s3_error<E>(
    aws_err: aws_sdk_s3::Error,
    wrap: impl FnOnce(aws_sdk_s3::Error) -> E,
) -> S3AttemptError<E> {
    if is_expired_token_error(&aws_err) {
        S3AttemptError::StsExpired(Box::new(aws_err))
    } else {
        S3AttemptError::Other(wrap(aws_err))
    }
}

/// Downloaded S3 ciphertext plus the metadata the decrypt step needs. The
/// body is either buffered in memory (single GET, below the multipart
/// threshold) or spilled to a tempfile by parallel ranged GETs (above it),
/// so large downloads never hold the whole blob in heap.
pub(super) struct S3Download {
    pub(super) body: S3DownloadBody,
    pub(super) digest: Option<String>,
    pub(super) file_metadata: Option<EncryptedFileMetadata>,
    /// On-cloud (pre-decryption) byte count, from the HEAD `Content-Length`.
    pub(super) cloud_byte_count: i64,
}

/// Where the downloaded ciphertext lives. `into_reader` yields a uniform
/// blocking `Read` over either shape for the decrypt/copy step.
pub(super) enum S3DownloadBody {
    InMemory(Bytes),
    Spilled(cloud_http::CloudSpilledBody),
}

impl S3DownloadBody {
    /// Consumes the body into a blocking `Read` over the ciphertext (a
    /// `Cursor` over the in-memory bytes, or a reader over the spilled file).
    pub(super) fn into_reader(self) -> std::io::Result<Box<dyn Read + Send>> {
        match self {
            // `Cursor<Bytes>` reads with no copy of the buffered ciphertext.
            S3DownloadBody::InMemory(bytes) => Ok(Box::new(Cursor::new(bytes))),
            // The decrypt/copy step only reads a spilled body for CSE, which is
            // always a `Temp`; a `Part` body is the final plaintext and is
            // finalized by rename, not read back. Handle both for totality.
            S3DownloadBody::Spilled(cloud_http::CloudSpilledBody::Temp(temp)) => {
                Ok(Box::new(multipart::SpilledReader::open(temp)?))
            }
            S3DownloadBody::Spilled(cloud_http::CloudSpilledBody::Part(path)) => {
                Ok(Box::new(std::fs::File::open(path)?))
            }
        }
    }
}

/// Downloads a file from S3. For SSE stages the encryption metadata headers
/// will be absent and `file_metadata` is `None`. See `upload_to_s3_or_skip`
/// for the `refresher` semantics; refreshed credentials are written into the
/// shared `StageInfoCache` rather than returned.
///
/// A HEAD probe runs first (matching Python/JDBC/ODBC) to learn the object
/// size and metadata: blobs at or above the multipart's multipart threshold
/// are fetched with parallel ranged GETs into a tempfile; smaller ones take
/// a single buffered GET. `cloud_byte_count` reflects the on-cloud
/// (pre-decryption) byte count from the HEAD `Content-Length`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn download_from_s3(
    stage_info: &StageInfo,
    filename: &str,
    base_policy: &RetryPolicy,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<S3Download, DownloadFileError> {
    let deadline = Deadline::from_budget(base_policy.max_elapsed);
    let file_permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    download_from_s3_admitted(
        stage_info,
        filename,
        base_policy,
        multipart,
        unsafe_file_write,
        spill_target,
        tx,
        transfer,
        deadline,
        file_permit,
    )
    .await
}

/// HEAD/whole-object GET vs ranged: ranged drops the file permit before
/// per-range acquires so files + ranges stay within the command budget.
enum S3DownloadPlan {
    Ready(S3Download),
    Ranged {
        creds: CloudCredentials,
        content_length: u64,
        digest: Option<String>,
        file_metadata: Option<EncryptedFileMetadata>,
        chunk_size: u64,
    },
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_from_s3_admitted(
    stage_info: &StageInfo,
    filename: &str,
    base_policy: &RetryPolicy,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<S3Download, DownloadFileError> {
    let s3_key = format!("{}{filename}", stage_info.key_prefix);
    let policy = s3_retry_policy(base_policy);
    let local_s3_client_cache = BatchS3ClientCache::new();
    let s3_client_cache = tx.s3_client_cache.unwrap_or(&local_s3_client_cache);

    let attempt = |creds: CloudCredentials| {
        let stage_info = with_creds(stage_info, creds);
        let s3_key = s3_key.clone();
        let policy = policy.clone();
        let file_permit = &file_permit;
        async move {
            let s3_client = resolve_s3_client(
                Some(s3_client_cache),
                &stage_info,
                SNOWFLAKE_DOWNLOAD_PROVIDER,
                &policy,
                tx.http_client.and_then(cloud_http::StorageHttpClient::s3),
                deadline,
                file_permit,
            )
            .await
            .map_err(|e| S3AttemptError::Other(DownloadFileError::from(e)))?;
            s3_download_attempt(
                &s3_client,
                &stage_info,
                &s3_key,
                multipart,
                &policy,
                deadline,
                file_permit,
            )
            .await
        }
    };

    match run_s3_with_sts_refresh(
        tx.refresher,
        &stage_info.creds,
        |e| download_file_error::StageInfoRefreshSnafu.into_error(e),
        |aws_err| download_file_error::S3DownloadSnafu.into_error(aws_err),
        attempt,
    )
    .await?
    {
        S3DownloadPlan::Ready(download) => Ok(download),
        S3DownloadPlan::Ranged {
            creds,
            content_length,
            digest,
            file_metadata,
            chunk_size,
        } => {
            drop(file_permit);
            tracing::debug!(
                "S3 ranged download: key={s3_key:?} content_length={content_length} \
                 chunk_size={chunk_size} concurrency={}",
                multipart.concurrency
            );
            let spilled = run_s3_with_sts_refresh(
                tx.refresher,
                &creds,
                |e| download_file_error::StageInfoRefreshSnafu.into_error(e),
                |aws_err| download_file_error::S3DownloadSnafu.into_error(aws_err),
                |creds: CloudCredentials| {
                    let stage_info = with_creds(stage_info, creds);
                    let s3_key = s3_key.clone();
                    let policy = policy.clone();
                    let transfer = transfer.clone();
                    async move {
                        let s3_client = resolve_s3_client_unprobed(
                            Some(s3_client_cache),
                            &stage_info,
                            SNOWFLAKE_DOWNLOAD_PROVIDER,
                            &policy,
                            tx.http_client.and_then(cloud_http::StorageHttpClient::s3),
                        )
                        .await
                        .map_err(|e| S3AttemptError::Other(DownloadFileError::from(e)))?;
                        s3_range_download(
                            &s3_client,
                            &stage_info,
                            &s3_key,
                            content_length,
                            chunk_size,
                            multipart,
                            unsafe_file_write,
                            spill_target,
                            &policy,
                            &transfer,
                        )
                        .await
                    }
                },
            )
            .await?;
            Ok(S3Download {
                body: S3DownloadBody::Spilled(spilled),
                digest,
                file_metadata,
                cloud_byte_count: content_length as i64,
            })
        }
    }
}

/// One download attempt: HEAD for size + metadata, then a single buffered GET
/// for small objects. Large objects return [`S3DownloadPlan::Ranged`] so the
/// caller can drop the file permit before per-range acquires. Run inside the
/// STS-refresh loop, so an `ExpiredToken` on HEAD or the whole GET retries
/// with fresh creds.
#[allow(clippy::too_many_arguments)]
async fn s3_download_attempt(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    deadline: Deadline,
    file_permit: &RequestPermit,
) -> Result<S3DownloadPlan, S3AttemptError<DownloadFileError>> {
    let head = s3_head_object(s3_client, stage_info, s3_key, policy, deadline, file_permit).await?;
    let content_length = head.content_length().unwrap_or(0).max(0) as u64;
    let metadata_map = head.metadata().cloned().unwrap_or_default();
    let (digest, file_metadata) =
        parse_s3_file_metadata(&metadata_map).map_err(S3AttemptError::Other)?;

    if multipart.should_chunk(content_length) {
        let chunk_size = multipart::compute_part_size(content_length, &MultipartConfig::S3)
            .context(download_file_error::FileTooLargeSnafu)
            .map_err(S3AttemptError::Other)?;
        return Ok(S3DownloadPlan::Ranged {
            creds: stage_info.creds.clone(),
            content_length,
            digest,
            file_metadata,
            chunk_size,
        });
    }

    Ok(S3DownloadPlan::Ready(S3Download {
        body: S3DownloadBody::InMemory(
            s3_get_whole(s3_client, stage_info, s3_key, policy, deadline, file_permit).await?,
        ),
        digest,
        file_metadata,
        cloud_byte_count: content_length as i64,
    }))
}

/// A streaming S3 GET, opened but not drained: the `ByteStream` body plus
/// the same digest/CSE metadata as `S3Download`. Unlike `S3Download`, the
/// body isn't buffered or spilled to disk — the caller drains it directly
/// (see `file_manager::open_s3_download_stream`). One request total: no
/// separate HEAD, since `GetObjectOutput` already exposes
/// `content_length`/`metadata`.
pub(super) struct S3StreamingDownload {
    pub(super) body: ByteStream,
    pub(super) permit: RequestPermit,
    pub(super) digest: Option<String>,
    pub(super) file_metadata: Option<EncryptedFileMetadata>,
    /// On-cloud byte count from the GET's `Content-Length`. `0` if absent
    /// (chunked transfer-encoding) or the object is empty — indistinguishable
    /// here, but S3 GETs practically always report a length.
    pub(super) cloud_byte_count: i64,
}

/// Opens a streaming GET against S3, returning the body as a `ByteStream`
/// with no buffering or disk spill (contrast [`download_from_s3`], which
/// fully materializes the object). See `upload_to_s3_or_skip` for
/// `refresher` semantics.
///
/// Only opening the GET is covered by the STS-refresh retry; once the body
/// streams, a transport failure surfaces as a read error with no retry.
pub(super) async fn download_from_s3_streaming(
    stage_info: &StageInfo,
    filename: &str,
    base_policy: &RetryPolicy,
    refresher: Option<&dyn StageInfoRefresher>,
    transfer: &TransferOp,
) -> Result<S3StreamingDownload, DownloadFileError> {
    let s3_key = format!("{}{filename}", stage_info.key_prefix);
    let policy = s3_retry_policy(base_policy);
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    let permit_ref = &permit;

    let attempt = |creds: CloudCredentials| {
        let stage_info = with_creds(stage_info, creds);
        let s3_key = s3_key.clone();
        let policy = policy.clone();
        async move {
            let s3_client = create_s3_client(
                &stage_info,
                SNOWFLAKE_DOWNLOAD_PROVIDER,
                &policy,
                None,
                deadline,
                permit_ref,
            )
            .await
            .map_err(|e| S3AttemptError::Other(DownloadFileError::from(e)))?;
            s3_get_streaming(
                &s3_client,
                &stage_info,
                &s3_key,
                &policy,
                deadline,
                permit_ref,
            )
            .await
        }
    };

    let (body, digest, file_metadata, cloud_byte_count) = run_s3_with_sts_refresh(
        refresher,
        &stage_info.creds,
        |e| download_file_error::StageInfoRefreshSnafu.into_error(e),
        |aws_err| download_file_error::S3DownloadSnafu.into_error(aws_err),
        attempt,
    )
    .await?;
    Ok(S3StreamingDownload {
        body,
        permit,
        digest,
        file_metadata,
        cloud_byte_count,
    })
}

/// One streaming GET attempt: issues `GetObject`, returns the body stream
/// plus digest/CSE metadata from its headers (no HEAD call). Folds
/// `ExpiredToken` into `StsExpired` so the STS-refresh loop can retry
/// opening the stream.
async fn s3_get_streaming(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<
    (
        ByteStream,
        Option<String>,
        Option<EncryptedFileMetadata>,
        i64,
    ),
    S3AttemptError<DownloadFileError>,
> {
    tracing::debug!(
        method = "GET",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        "S3 GetObject (streaming)"
    );
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(download_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<DownloadFileError>>(
                s3_client
                    .get_object()
                    .bucket(stage_info.bucket.clone())
                    .key(s3_key)
                    .send()
                    .await,
            )
        },
    )
    .await?;
    let out = match send_result {
        Ok(out) => out,
        Err(sdk_err) => {
            tracing::warn!(
                cause = std::any::type_name_of_val(&sdk_err),
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 GetObject (streaming) failed"
            );
            return Err(map_s3_error(aws_sdk_s3::Error::from(sdk_err), |e| {
                download_file_error::S3DownloadSnafu.into_error(e)
            }));
        }
    };

    let cloud_byte_count = out.content_length().unwrap_or(0).max(0);
    let metadata_map = out.metadata().cloned().unwrap_or_default();
    let (digest, file_metadata) =
        parse_s3_file_metadata(&metadata_map).map_err(S3AttemptError::Other)?;

    Ok((out.body, digest, file_metadata, cloud_byte_count))
}

/// Parses the `sfc-digest` and the CSE metadata headers (`x-amz-matdesc` /
/// `x-amz-key` / `x-amz-iv`) from an S3 user-metadata map. All three CSE
/// headers must be present together or all absent (SSE); a partial set is an
/// error.
fn parse_s3_file_metadata(
    metadata_map: &HashMap<String, String>,
) -> Result<(Option<String>, Option<EncryptedFileMetadata>), DownloadFileError> {
    let digest = metadata_map.get(S3_META_SFC_DIGEST).cloned();
    let mat_desc = metadata_map.get("x-amz-matdesc");
    let encrypted_key = metadata_map.get("x-amz-key");
    let iv = metadata_map.get("x-amz-iv");

    let file_metadata = match (mat_desc, encrypted_key, iv) {
        (Some(mat_desc_str), Some(key), Some(iv_val)) => {
            let material_desc: MaterialDescription = serde_json::from_str(mat_desc_str)
                .context(download_file_error::DeserializationSnafu)?;
            Some(EncryptedFileMetadata {
                encrypted_key: key.to_owned(),
                iv: iv_val.to_owned(),
                material_desc,
            })
        }
        (None, None, None) => None,
        _ => {
            return download_file_error::MissingFileMetadataSnafu {
                field: "partial encryption headers (x-amz-matdesc, x-amz-key, x-amz-iv)"
                    .to_string(),
            }
            .fail();
        }
    };
    Ok((digest, file_metadata))
}

/// HEAD probe for object size + metadata. Folds `ExpiredToken` into
/// `StsExpired`.
async fn s3_head_object(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<aws_sdk_s3::operation::head_object::HeadObjectOutput, S3AttemptError<DownloadFileError>>
{
    tracing::debug!(
        method = "HEAD",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        "S3 HeadObject"
    );
    let send_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(download_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            Ok::<_, S3AttemptError<DownloadFileError>>(
                s3_client
                    .head_object()
                    .bucket(stage_info.bucket.clone())
                    .key(s3_key)
                    .send()
                    .await,
            )
        },
    )
    .await?;
    match send_result {
        Ok(out) => Ok(out),
        Err(sdk_err) => {
            tracing::warn!(
                cause = std::any::type_name_of_val(&sdk_err),
                bucket = %stage_info.bucket,
                key = ?s3_key,
                "S3 HeadObject failed"
            );
            Err(map_s3_error(aws_sdk_s3::Error::from(sdk_err), |e| {
                download_file_error::S3DownloadSnafu.into_error(e)
            }))
        }
    }
}

/// Collects an S3 GET response body into `Bytes`, mapping a stream error into a
/// `ByteStream` download error. Shared by the single-GET and ranged-GET paths.
async fn collect_s3_body(
    out: aws_sdk_s3::operation::get_object::GetObjectOutput,
) -> Result<Bytes, S3AttemptError<DownloadFileError>> {
    out.body
        .collect()
        .await
        .map(|agg| agg.into_bytes())
        .map_err(|e| S3AttemptError::Other(download_file_error::ByteStreamSnafu.into_error(e)))
}

/// Single buffered GET of the whole object body. Folds `ExpiredToken` into
/// `StsExpired`.
async fn s3_get_whole(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<Bytes, S3AttemptError<DownloadFileError>> {
    tracing::debug!(
        method = "GET",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        "S3 GetObject"
    );
    cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(download_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            let out = match s3_client
                .get_object()
                .bucket(stage_info.bucket.clone())
                .key(s3_key)
                .send()
                .await
            {
                Ok(out) => out,
                Err(sdk_err) => {
                    tracing::warn!(
                        cause = std::any::type_name_of_val(&sdk_err),
                        bucket = %stage_info.bucket,
                        key = ?s3_key,
                        "S3 GetObject failed"
                    );
                    return Err(map_s3_error(aws_sdk_s3::Error::from(sdk_err), |e| {
                        download_file_error::S3DownloadSnafu.into_error(e)
                    }));
                }
            };
            collect_s3_body(out).await
        },
    )
    .await
}

/// Downloads the object with parallel ranged GETs into a pre-allocated file,
/// returning the assembled [`CloudSpilledBody`](cloud_http::CloudSpilledBody).
/// Ranges are fetched up to `concurrency` at a time and written at their
/// absolute offset (`pwrite`), so out-of-order completion is fine. Thin
/// wrapper around the shared [`cloud_http::assemble_ranged_download`] helper.
#[allow(clippy::too_many_arguments)]
async fn s3_range_download(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    content_length: u64,
    chunk_size: u64,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    target: cloud_http::CloudSpillTarget<'_>,
    policy: &RetryPolicy,
    transfer: &TransferOp,
) -> Result<cloud_http::CloudSpilledBody, S3AttemptError<DownloadFileError>> {
    let mk_temp_err = |detail: String| {
        S3AttemptError::Other(download_file_error::TempFileSnafu { detail }.build())
    };

    cloud_http::assemble_ranged_download(
        content_length,
        chunk_size,
        multipart.concurrency,
        target,
        unsafe_file_write,
        mk_temp_err,
        mk_temp_err,
        move |range| async move {
            let deadline = Deadline::from_budget(policy.max_elapsed);
            let permit = deadline
                .acquire(transfer, RequestKind::RangedGet)
                .await
                .map_err(|e| S3AttemptError::Other(DownloadFileError::from(e)))?;
            s3_get_range(
                s3_client, stage_info, s3_key, &range, policy, deadline, &permit,
            )
            .await
        },
    )
    .await
}

/// Ranged GET of `[range.start, range.end]`, returning the body bytes. Folds
/// `ExpiredToken` into `StsExpired`.
async fn s3_get_range(
    s3_client: &S3Client,
    stage_info: &StageInfo,
    s3_key: &str,
    range: &multipart::DownloadRange,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<Bytes, S3AttemptError<DownloadFileError>> {
    let range_header = format!("bytes={}-{}", range.start, range.end);
    tracing::debug!(
        method = "GET",
        bucket = %stage_info.bucket,
        key = ?s3_key,
        range = %range_header,
        "S3 GetObject (ranged)"
    );
    cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| S3AttemptError::Other(download_deadline_error(elapsed, budget)),
        |_remaining_policy| async move {
            let out = match s3_client
                .get_object()
                .bucket(stage_info.bucket.clone())
                .key(s3_key)
                .range(range_header)
                .send()
                .await
            {
                Ok(out) => out,
                Err(sdk_err) => {
                    tracing::warn!(
                        cause = std::any::type_name_of_val(&sdk_err),
                        bucket = %stage_info.bucket,
                        key = ?s3_key,
                        "S3 GetObject (ranged) failed"
                    );
                    return Err(map_s3_error(aws_sdk_s3::Error::from(sdk_err), |e| {
                        download_file_error::S3DownloadSnafu.into_error(e)
                    }));
                }
            };
            collect_s3_body(out).await
        },
    )
    .await
}

/// Returns a retry policy tuned for S3 file-transfer operations.
///
/// Mirrors the shape and budget of the GCS/Azure policies so that cross-cloud
/// behavior is consistent: exponential backoff from 1s to 16s, and a total
/// retry budget of 600s (2× `REQUEST_TIMEOUT_SECS`) so at least one
/// full-timeout attempt can complete before the budget expires.
///
/// The AWS SDK's standard retry strategy already covers transient transport
/// errors, 5xx server errors, and throttling (429, SlowDown). 403 is left to
/// the SDK's defaults: unlike GCS/Azure (where 403 commonly means "token not
/// yet propagated" / "SAS clock skew"), S3 returns 403 for genuine AccessDenied
/// and retrying is rarely productive — an expired STS token surfaces as a
/// non-retryable 403 and the caller can re-fetch credentials via a new PUT/GET
/// parse. Batch transfers reuse one [`BatchS3ClientCache`] client per command
/// and rebuild it when the STS fingerprint changes after refresh.
///
/// Unlike GCS/Azure, S3 has no driver-side retry loop: the AWS SDK owns retry
/// (see `to_aws_retry_config` / `create_s3_client`), so there is no
/// `&RetryPolicy` threaded through a driver loop and no zero-backoff test seam
/// to inject — only policy-shape unit tests below.
pub(crate) fn s3_retry_policy(base: &RetryPolicy) -> RetryPolicy {
    let mut policy = base.clone();
    policy.per_request_timeout = Some(Duration::from_secs(REQUEST_TIMEOUT_SECS));
    policy
}

/// Translates the driver's `RetryPolicy` into the AWS SDK's `RetryConfig`.
///
/// The SDK owns the retry loop for S3, so we hand it our knobs — attempt count
/// and backoff bounds — and let it classify errors. AWS's standard mode already
/// retries transient transport faults, 5xx, and throttling (429, SlowDown)
/// with exponential backoff and jitter.
fn to_aws_retry_config(policy: &RetryPolicy) -> AwsRetryConfig {
    AwsRetryConfig::standard()
        .with_max_attempts(policy.max_attempts)
        .with_initial_backoff(policy.backoff.base)
        .with_max_backoff(policy.backoff.cap)
}

/// Builds the SDK's `TimeoutConfig` from our policy. Applied once on the
/// shared S3 client — not on per-request `config_override`.
///
/// - `operation_attempt_timeout` bounds a single try (so retries are actually
///   triggered on stuck connections rather than hanging forever).
/// - `operation_timeout` bounds the total retry budget.
fn to_aws_timeout_config(policy: &RetryPolicy) -> AwsTimeoutConfig {
    let mut builder = AwsTimeoutConfig::builder();
    if let Some(budget) = policy.max_elapsed {
        builder = builder.operation_timeout(budget);
    }
    if let Some(per_attempt) = policy.per_request_timeout {
        builder = builder.operation_attempt_timeout(per_attempt);
    }
    builder.build()
}

/// One `S3Client` per PUT/GET command, shared across concurrent files.
/// Rebuilt when the STS session token (or key id) changes after refresh.
#[derive(Clone)]
pub(crate) struct BatchS3ClientCache {
    inner: std::sync::Arc<AsyncMutex<Option<CachedS3Client>>>,
}

struct CachedS3Client {
    creds_fingerprint: String,
    client: S3Client,
}

impl BatchS3ClientCache {
    pub(crate) fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(AsyncMutex::new(None)),
        }
    }
}

/// SHA-256 fingerprint of the STS credentials wired into an `S3Client`. The
/// session token rotates on refresh even when the access key id stays the same.
fn s3_creds_fingerprint(creds: &CloudCredentials) -> Option<String> {
    match creds {
        CloudCredentials::S3 {
            aws_key_id,
            aws_token,
            ..
        } => {
            let token = aws_token
                .as_ref()
                .map(|t| t.reveal().as_str())
                .unwrap_or("");
            let material = format!("{}:{token}", aws_key_id.reveal());
            Some(hex::encode(
                digest::digest(&digest::SHA256, material.as_bytes()).as_ref(),
            ))
        }
        _ => None,
    }
}

/// Returns a batch-cached `S3Client` when `cache` is present, otherwise builds
/// a fresh one (single-file callers and tests).
async fn resolve_s3_client(
    cache: Option<&BatchS3ClientCache>,
    stage_info: &StageInfo,
    provider_name: &'static str,
    policy: &RetryPolicy,
    shared_http: Option<&AwsSdkReqwestClient>,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<S3Client, CreateS3ClientError> {
    resolve_or_create_s3_client(cache, stage_info, |info| {
        Box::pin(create_s3_client(
            info,
            provider_name,
            policy,
            shared_http,
            deadline,
            permit,
        ))
    })
    .await
}

async fn resolve_s3_client_unprobed(
    cache: Option<&BatchS3ClientCache>,
    stage_info: &StageInfo,
    provider_name: &'static str,
    policy: &RetryPolicy,
    shared_http: Option<&AwsSdkReqwestClient>,
) -> Result<S3Client, CreateS3ClientError> {
    resolve_or_create_s3_client(cache, stage_info, |info| {
        Box::pin(create_s3_client_unprobed(
            info,
            provider_name,
            policy,
            shared_http,
        ))
    })
    .await
}

async fn resolve_or_create_s3_client<'a, F>(
    cache: Option<&'a BatchS3ClientCache>,
    stage_info: &'a StageInfo,
    create: impl FnOnce(&'a StageInfo) -> F,
) -> Result<S3Client, CreateS3ClientError>
where
    F: Future<Output = Result<S3Client, CreateS3ClientError>>,
{
    if let (Some(cache), Some(fingerprint)) = (cache, s3_creds_fingerprint(&stage_info.creds)) {
        let mut guard = cache.inner.lock().await;
        if let Some(cached) = guard.as_ref()
            && cached.creds_fingerprint == fingerprint
        {
            return Ok(cached.client.clone());
        }

        let client = create(stage_info).await?;
        *guard = Some(CachedS3Client {
            creds_fingerprint: fingerprint,
            client: client.clone(),
        });
        return Ok(client);
    }

    create(stage_info).await
}

async fn load_s3_sdk_config(
    stage_info: &StageInfo,
    provider_name: &'static str,
    policy: &RetryPolicy,
    shared: Option<&AwsSdkReqwestClient>,
) -> Result<SdkConfig, CreateS3ClientError> {
    let super::types::CloudCredentials::S3 {
        ref aws_key_id,
        ref aws_secret_key,
        ref aws_token,
    } = stage_info.creds
    else {
        return Err(CreateS3ClientError::MissingCredentials);
    };

    let credentials = Credentials::new(
        aws_key_id.reveal(),
        aws_secret_key.reveal(),
        aws_token.as_ref().map(|token| token.reveal().to_string()),
        None,
        provider_name,
    );

    // Build the HTTP client over the same reqwest transport Azure/GCS use, so S3
    // honours the connection's full TLS policy (version window, CRL, custom root
    // store) and proxy handling (explicit proxy, `no_proxy`, `use_proxy_env`)
    // through one shared implementation. Fails the build on a bad custom root
    // store or CRL verifier, matching Azure/GCS.
    let http_client = match shared {
        Some(client) => client.clone(),
        None => AwsSdkReqwestClient::build_prepared(
            &stage_info.transport.tls_config,
            Some(&stage_info.transport.proxy_config),
            stage_info.transport.crl_manager.clone(),
            stage_info.transport.root_store_provider.clone(),
        )
        .await
        .map_err(CreateS3ClientError::HttpClient)?,
    };

    let loader = aws_config::defaults(BehaviorVersion::latest())
        .credentials_provider(credentials)
        .region(Region::new(stage_info.region.clone()))
        .retry_config(to_aws_retry_config(policy))
        // Client-level only. A per-request TimeoutConfig overlay, especially
        // `operation_attempt_timeout`, regresses S3 PUT/GET throughput.
        .timeout_config(to_aws_timeout_config(policy))
        .http_client(crate::tls::aws_http_client::reqwest_aws_http_client(
            http_client,
        ));
    Ok(loader.load().await)
}

async fn create_s3_client(
    stage_info: &StageInfo,
    provider_name: &'static str,
    policy: &RetryPolicy,
    shared: Option<&AwsSdkReqwestClient>,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<S3Client, CreateS3ClientError> {
    let config = load_s3_sdk_config(stage_info, provider_name, policy, shared).await?;
    let accelerate = resolve_acceleration(stage_info, &config, policy, deadline, permit).await;
    let endpoint_url = resolve_s3_endpoint(stage_info, accelerate);
    Ok(build_s3_client(&config, endpoint_url))
}

async fn create_s3_client_unprobed(
    stage_info: &StageInfo,
    provider_name: &'static str,
    policy: &RetryPolicy,
    shared: Option<&AwsSdkReqwestClient>,
) -> Result<S3Client, CreateS3ClientError> {
    let config = load_s3_sdk_config(stage_info, provider_name, policy, shared).await?;
    let accelerate = cached_acceleration(&stage_info.bucket).unwrap_or(false);
    Ok(build_s3_client(
        &config,
        resolve_s3_endpoint(stage_info, accelerate),
    ))
}

/// Builds an `S3Client` from a shared `SdkConfig`, optionally pinning an
/// explicit endpoint. Shared by `create_s3_client` and the probe path so
/// they wire the AWS config the same way.
fn build_s3_client(config: &SdkConfig, endpoint_url: Option<String>) -> S3Client {
    let mut s3_config = aws_sdk_s3::config::Builder::from(config);
    // Snowflake PUT uploads already know the body length (file metadata or analytic
    // ciphertext length) and match libsnowflakeclient: plain `UNSIGNED-PAYLOAD` with
    // `Content-Length`, not the SDK default `WhenSupported` aws-chunked CRC32 trailer.
    s3_config = s3_config.request_checksum_calculation(RequestChecksumCalculation::WhenRequired);
    if let Some(ep) = endpoint_url {
        tracing::debug!("Using S3 endpoint: {ep}");
        s3_config = s3_config.endpoint_url(ep);
    }
    S3Client::from_conf(s3_config.build())
}

/// Decides whether to route this stage through the S3 Transfer Acceleration
/// global endpoint. Mirrors the Python connector's behaviour: probe the
/// bucket once, cache the result, never probe internal stages or stages
/// that already pin a custom endpoint (FIPS / VPCE).
async fn resolve_acceleration(
    stage_info: &StageInfo,
    config: &SdkConfig,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> bool {
    if should_skip_acceleration_probe(stage_info) {
        return false;
    }
    if let Some(cached) = cached_acceleration(&stage_info.bucket) {
        return cached;
    }
    // Probe with the same endpoint we'd use without acceleration; if the
    // bucket turns out to be accelerated, the caller rebuilds the client
    // with the accelerate endpoint instead.
    let probe_endpoint = resolve_s3_endpoint(stage_info, false);
    let probe_client = build_s3_client(config, probe_endpoint);
    let enabled = match probe_acceleration_enabled(
        &probe_client,
        &stage_info.bucket,
        policy,
        deadline,
        permit,
    )
    .await
    {
        Ok(enabled) => enabled,
        Err(error) => {
            tracing::debug!(
                "S3 transfer-acceleration probe failed for bucket {}: {error:?}; treating as disabled",
                stage_info.bucket
            );
            false
        }
    };
    store_acceleration(&stage_info.bucket, enabled);
    enabled
}

/// Skips the probe for internal (`sfc-*`) stages and for stages that have
/// an explicit endpoint set (FIPS / VPCE / custom): both are incompatible
/// with transfer acceleration and the probe would just waste an HTTP call.
fn should_skip_acceleration_probe(stage_info: &StageInfo) -> bool {
    stage_info.endpoint.is_some() || stage_info.bucket.starts_with(INTERNAL_STAGE_BUCKET_PREFIX)
}

/// Issues `GetBucketAccelerateConfiguration` and returns whether the bucket
/// has acceleration enabled. Any error (network, AccessDenied, malformed
/// response) is treated as "disabled" so the caller falls through to the
/// regular endpoint — acceleration is a throughput optimisation, not a
/// correctness requirement.
async fn probe_acceleration_enabled(
    client: &S3Client,
    bucket: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<bool, CreateS3ClientError> {
    cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| CreateS3ClientError::DeadlineExceeded { elapsed, budget },
        |_remaining_policy| async move {
            match client
                .get_bucket_accelerate_configuration()
                .bucket(bucket)
                .send()
                .await
            {
                Ok(out) => Ok(matches!(
                    out.status(),
                    Some(BucketAccelerateStatus::Enabled)
                )),
                Err(e) => {
                    tracing::debug!(
                        "S3 transfer-acceleration probe failed for bucket {bucket}: {e}; treating as disabled"
                    );
                    Ok(false)
                }
            }
        },
    )
    .await
}

/// Process-wide cache of probe results keyed by bucket name. Buckets very
/// rarely flip the acceleration setting, so a permanent cache is acceptable
/// and matches Python's per-storage-client cache in practice.
static ACCELERATION_CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();

fn acceleration_cache() -> &'static Mutex<HashMap<String, bool>> {
    ACCELERATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_acceleration(bucket: &str) -> Option<bool> {
    acceleration_cache().lock_recover().get(bucket).copied()
}

fn store_acceleration(bucket: &str, enabled: bool) {
    acceleration_cache()
        .lock_recover()
        .insert(bucket.to_string(), enabled);
}

/// Resolves the explicit S3 endpoint URL to hand to the AWS SDK builder, or
/// `None` to let the SDK derive the endpoint from the region.
///
/// Precedence (matches `snowflake-jdbc` and `libsnowflakeclient`, with
/// transfer-acceleration support layered on top — Python connector parity):
/// 1. `stage_info.endpoint` set (FIPS / VPCE / custom): used verbatim, with
///    `https://` prepended if no scheme is present. Wins over acceleration.
/// 2. `accelerate` true: route to `s3-accelerate.amazonaws.com`. The caller
///    has already verified the bucket has acceleration enabled.
/// 3. `stage_info.use_s3_regional_url` set: route to
///    `s3.<region>.amazonaws.com[.cn]`.
/// 4. Otherwise: `None` — the SDK uses its default endpoint resolver, which
///    handles standard regions, GovCloud, and `cn-*` correctly on its own.
///
/// Extracted as a pure function so callers (and tests) can verify the chosen
/// endpoint without going through `aws_sdk_s3::Config`, which doesn't expose
/// the configured URL.
fn resolve_s3_endpoint(stage_info: &StageInfo, accelerate: bool) -> Option<String> {
    if let Some(ep) = stage_info.endpoint.as_deref() {
        let endpoint_url = if ep.starts_with("https://") || ep.starts_with("http://") {
            ep.to_string()
        } else {
            format!("https://{ep}")
        };
        return Some(endpoint_url);
    }
    if accelerate {
        return Some(S3_ACCELERATE_ENDPOINT.to_string());
    }
    if stage_info.use_s3_regional_url {
        return Some(regional_s3_endpoint(&stage_info.region));
    }
    None
}

/// Builds the S3 regional endpoint URL for a given region. China regions
/// (`cn-*`) use the `amazonaws.com.cn` suffix; everything else uses
/// `amazonaws.com`. Mirrors `getDomainSuffixForRegionalUrl` in
/// snowflake-jdbc's `SnowflakeS3Client`.
fn regional_s3_endpoint(region: &str) -> String {
    let suffix = if region.to_ascii_lowercase().starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    format!("https://s3.{region}.{suffix}")
}

fn upload_deadline_error(elapsed: Duration, budget: Duration) -> UploadFileError {
    upload_file_error::DeadlineExceededSnafu { elapsed, budget }.build()
}

fn upload_admission_error(source: AcquireError) -> UploadFileError {
    upload_file_error::AdmissionSnafu.into_error(source)
}

fn download_deadline_error(elapsed: Duration, budget: Duration) -> DownloadFileError {
    download_file_error::DeadlineExceededSnafu { elapsed, budget }.build()
}

fn download_admission_error(source: AcquireError) -> DownloadFileError {
    download_file_error::AdmissionSnafu.into_error(source)
}

/// Error returned when `create_s3_client` cannot produce an `S3Client`: the stage
/// carries non-S3 credentials, or the TLS/proxy-configured HTTP client failed to
/// build (mirroring Azure/GCS, which also surface a
/// `configure_storage_client_builder` failure rather than silently continuing).
#[derive(Debug)]
enum CreateS3ClientError {
    MissingCredentials,
    HttpClient(crate::tls::error::TlsError),
    DeadlineExceeded { elapsed: Duration, budget: Duration },
}

impl From<CreateS3ClientError> for UploadFileError {
    fn from(err: CreateS3ClientError) -> Self {
        match err {
            CreateS3ClientError::MissingCredentials => {
                upload_file_error::MissingS3CredentialsSnafu.build()
            }
            CreateS3ClientError::HttpClient(source) => {
                upload_file_error::HttpClientBuildSnafu.into_error(source)
            }
            CreateS3ClientError::DeadlineExceeded { elapsed, budget } => {
                upload_deadline_error(elapsed, budget)
            }
        }
    }
}

impl From<CreateS3ClientError> for DownloadFileError {
    fn from(err: CreateS3ClientError) -> Self {
        match err {
            CreateS3ClientError::MissingCredentials => {
                download_file_error::MissingS3CredentialsSnafu.build()
            }
            CreateS3ClientError::HttpClient(source) => {
                download_file_error::HttpClientBuildSnafu.into_error(source)
            }
            CreateS3ClientError::DeadlineExceeded { elapsed, budget } => {
                download_deadline_error(elapsed, budget)
            }
        }
    }
}

/// `pub` because it is a `source` field on the public
/// `FileManagerError::S3Upload`; `pub(super)` trips `private_interfaces`.
#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum UploadFileError {
    #[snafu(display("S3 request deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("S3 request admission failed"))]
    Admission {
        source: crate::governor::AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to open upload source for S3 PUT: {detail}"))]
    SourceOpen {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to upload file to S3"))]
    S3Upload {
        #[snafu(source(from(aws_sdk_s3::Error, Box::new)))]
        source: Box<aws_sdk_s3::Error>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("File too large for S3 multipart upload"))]
    FileTooLarge {
        #[snafu(source(from(multipart::FileTooLargeError, Box::new)))]
        source: Box<multipart::FileTooLargeError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to read upload source for an S3 multipart part: {detail}"))]
    SourceRead {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to start S3 multipart upload: {detail}"))]
    S3MultipartCreate {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to upload S3 multipart part {part_number}: {detail}"))]
    S3UploadPart {
        part_number: i32,
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to complete S3 multipart upload: {detail}"))]
    S3MultipartComplete {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to check if file exists in S3"))]
    S3Head {
        #[snafu(source(from(aws_sdk_s3::Error, Box::new)))]
        source: Box<aws_sdk_s3::Error>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to serialize metadata during file upload"))]
    Serialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing S3 credentials"))]
    MissingS3Credentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to build the S3 HTTP client"))]
    HttpClientBuild {
        #[snafu(source(from(crate::tls::error::TlsError, Box::new)))]
        source: Box<crate::tls::error::TlsError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh S3 stage credentials after ExpiredToken"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
}

/// `pub` for the same reason as [`UploadFileError`] — a `source` field on the
/// public `FileManagerError::S3Download`.
#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum DownloadFileError {
    #[snafu(display("S3 request deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("S3 request admission failed"))]
    Admission {
        source: crate::governor::AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to download file from S3"))]
    S3Download {
        #[snafu(source(from(aws_sdk_s3::Error, Box::new)))]
        source: Box<aws_sdk_s3::Error>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to deserialize metadata during file download"))]
    Deserialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("File metadata missing: {field}"))]
    MissingFileMetadata {
        field: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to read byte stream from S3"))]
    ByteStream {
        source: aws_sdk_s3::primitives::ByteStreamError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Object too large to download from S3"))]
    FileTooLarge {
        #[snafu(source(from(multipart::FileTooLargeError, Box::new)))]
        source: Box<multipart::FileTooLargeError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to stage S3 ranged download to a temp file: {detail}"))]
    TempFile {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing S3 credentials"))]
    MissingS3Credentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to build the S3 HTTP client"))]
    HttpClientBuild {
        #[snafu(source(from(crate::tls::error::TlsError, Box::new)))]
        source: Box<crate::tls::error::TlsError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh S3 stage credentials after ExpiredToken"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
}

impl From<AcquireWaitError> for UploadFileError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => upload_admission_error(source),
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                upload_deadline_error(elapsed, budget)
            }
        }
    }
}

impl From<AcquireWaitError> for DownloadFileError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => download_admission_error(source),
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                download_deadline_error(elapsed, budget)
            }
        }
    }
}

// --- Unit tests ---

#[cfg(test)]
mod tests {
    use super::super::governor_test_util::{
        notified_soon, start_stalled_206_range_server, wait_until,
    };
    use super::super::multipart::MultipartParams;
    use super::super::prepared_upload_with_digest;
    use super::*;
    use crate::config::retry::RetryPolicy;
    use crate::governor::Governor;
    use bytes::Bytes;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::sync::Notify;

    fn base_policy() -> RetryPolicy {
        use crate::config::param_store::ParamStore;
        RetryPolicy::put_get(&ParamStore::new())
    }

    fn base_policy_with_attempts(n: u32) -> RetryPolicy {
        let mut p = base_policy();
        p.max_attempts = n;
        p
    }

    fn zero_backoff_policy_with_attempts(n: u32) -> RetryPolicy {
        let mut p = base_policy_with_attempts(n);
        p.backoff.base = Duration::ZERO;
        p.backoff.cap = Duration::ZERO;
        p
    }

    #[tokio::test]
    async fn s3_stream_producer_holds_permit_until_abort() {
        let governor = Governor::try_with_capacity(1).expect("test governor");
        let producer_op = governor.register_command(32);
        let waiter_op = governor.register_command(32);
        let permit = producer_op
            .acquire(RequestKind::WholeObjectGet)
            .await
            .expect("producer permit");
        let pending = futures::stream::pending::<Result<Frame<Bytes>, std::io::Error>>();
        let body = ByteStream::new(SdkBody::from_body_1_x(StreamBody::new(pending)));
        let (_reader, abort) = cloud_http::spawn_s3_byte_stream_producer(body, permit);
        let waiter =
            tokio::spawn(async move { waiter_op.acquire(RequestKind::WholeObjectGet).await });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        abort.abort();
        let waiter_permit = waiter
            .await
            .expect("waiter task join")
            .expect("waiter permit after abort");
        assert_eq!(governor.in_flight(), 1);
        drop(waiter_permit);
        assert_eq!(governor.in_flight(), 0);
    }

    #[test]
    fn s3_retry_policy_max_attempts() {
        let policy = s3_retry_policy(&base_policy_with_attempts(25));
        assert_eq!(policy.max_attempts, 25);
        assert_eq!(to_aws_retry_config(&policy).max_attempts(), 25);

        assert_eq!(
            s3_retry_policy(&base_policy_with_attempts(1)).max_attempts,
            1
        );
    }

    #[test]
    fn s3_retry_policy_backoff_bounds() {
        let policy = s3_retry_policy(&base_policy());
        assert_eq!(policy.backoff.base, Duration::from_millis(250));
        assert_eq!(policy.backoff.cap, Duration::from_secs(16));
        assert_eq!(policy.backoff.factor, 2.0);
    }

    #[test]
    fn s3_retry_policy_max_elapsed_exceeds_request_timeout() {
        let policy = s3_retry_policy(&base_policy());
        assert!(
            policy.max_elapsed > Some(Duration::from_secs(REQUEST_TIMEOUT_SECS)),
            "retry budget must exceed a single request timeout"
        );
        assert_eq!(policy.max_elapsed, Some(Duration::from_secs(600)));
    }

    #[test]
    fn s3_retry_policy_has_per_request_timeout() {
        let policy = s3_retry_policy(&base_policy());
        assert_eq!(
            policy.per_request_timeout,
            Some(Duration::from_secs(REQUEST_TIMEOUT_SECS)),
            "per_request_timeout must be set so the SDK cancels stuck attempts"
        );
    }

    #[test]
    fn to_aws_retry_config_translates_policy() {
        let policy = s3_retry_policy(&base_policy());
        let aws = to_aws_retry_config(&policy);
        assert_eq!(aws.max_attempts(), policy.max_attempts);
        assert_eq!(aws.initial_backoff(), policy.backoff.base);
        assert_eq!(aws.max_backoff(), policy.backoff.cap);
    }

    #[test]
    fn to_aws_timeout_config_sets_attempt_and_operation_timeouts() {
        let policy = s3_retry_policy(&base_policy());
        let cfg = to_aws_timeout_config(&policy);
        assert_eq!(cfg.operation_timeout(), policy.max_elapsed);
        assert_eq!(cfg.operation_attempt_timeout(), policy.per_request_timeout);
    }

    // --- Regional endpoint construction ---

    #[test]
    fn regional_s3_endpoint_default_suffix() {
        assert_eq!(
            regional_s3_endpoint("us-east-1"),
            "https://s3.us-east-1.amazonaws.com"
        );
    }

    #[test]
    fn regional_s3_endpoint_china_suffix() {
        assert_eq!(
            regional_s3_endpoint("cn-north-1"),
            "https://s3.cn-north-1.amazonaws.com.cn"
        );
    }

    #[test]
    fn regional_s3_endpoint_china_match_is_case_insensitive() {
        // GS could conceivably send the region in upper case; the suffix
        // detection must not depend on case.
        assert_eq!(
            regional_s3_endpoint("CN-NORTH-1"),
            "https://s3.CN-NORTH-1.amazonaws.com.cn"
        );
    }

    #[test]
    fn regional_s3_endpoint_govcloud_uses_default_suffix() {
        // GovCloud regions are still under amazonaws.com (e.g.
        // s3.us-gov-west-1.amazonaws.com); only `cn-*` gets the .cn TLD.
        assert_eq!(
            regional_s3_endpoint("us-gov-west-1"),
            "https://s3.us-gov-west-1.amazonaws.com"
        );
    }

    // --- Endpoint resolution ---
    //
    // Exercises the cases the AWS SDK can't surface for us because
    // `aws_sdk_s3::Config` does not expose the resolved URL: explicit
    // endpoint, regional flag, accelerate, neither, and scheme-less
    // endpoint.

    use crate::file_manager::types::LocationType;
    use crate::sensitive::SensitiveString;

    fn s3_stage(endpoint: Option<&str>, use_s3_regional_url: bool) -> StageInfo {
        StageInfo {
            location_type: LocationType::S3,
            bucket: "my-bucket".to_string(),
            key_prefix: "prefix/".to_string(),
            region: "us-east-1".to_string(),
            creds: CloudCredentials::S3 {
                aws_key_id: "k".into(),
                aws_secret_key: SensitiveString::from("s"),
                aws_token: Some(SensitiveString::from("t")),
            },
            endpoint: endpoint.map(str::to_string),
            presigned_url: None,
            use_virtual_url: false,
            use_regional_url: false,
            use_s3_regional_url,
            storage_account: None,
            transport: crate::file_manager::StageTransport {
                tls_config: crate::tls::config::TlsConfig::default(),
                crl_manager: crate::crl::CrlManager::new().connection_crl(),
                root_store_provider: crate::tls::RootStoreProvider::new(),
                proxy_config: crate::tls::config::ProxyConfig::default(),
                transfer: crate::governor::Governor::new().register_command(1),
            },
        }
    }

    // --- ExpiredToken detector ---
    //
    // Constructing `aws_sdk_s3::Error` with a chosen error code is a little
    // awkward because `Error::Unhandled` has private fields, but any typed
    // variant carries metadata via its builder. `NoSuchKey` is convenient —
    // we pin an arbitrary code onto its `ErrorMetadata` and upcast. This
    // exercises the real `ProvideErrorMetadata::code` path the production
    // detector relies on.

    use aws_sdk_s3::Error as S3Error;
    use aws_sdk_s3::error::ErrorMetadata;
    use aws_sdk_s3::types::error::NoSuchKey;

    fn s3_error_with_code(code: &str) -> S3Error {
        S3Error::NoSuchKey(
            NoSuchKey::builder()
                .meta(ErrorMetadata::builder().code(code).build())
                .build(),
        )
    }

    fn s3_error_without_code() -> S3Error {
        S3Error::NoSuchKey(NoSuchKey::builder().build())
    }

    #[test]
    fn expired_token_code_is_detected() {
        assert!(is_expired_token_error(&s3_error_with_code("ExpiredToken")));
    }

    #[test]
    fn object_exists_precondition_codes_are_detected_exactly() {
        for code in ["PreconditionFailed", "ObjectAlreadyExists"] {
            assert!(
                is_object_exists_precondition_error(&s3_error_with_code(code)),
                "{code} must map to the normal conditional-create skip outcome"
            );
        }
        for code in [
            "ConditionalRequestConflict",
            "AccessDenied",
            "Conflict",
            "AlreadyExists",
            "SlowDown",
        ] {
            assert!(
                !is_object_exists_precondition_error(&s3_error_with_code(code)),
                "{code} must remain an upload error"
            );
        }
    }

    #[test]
    fn other_aws_codes_are_not_treated_as_expired_token() {
        // These are the close-but-different codes that must NOT trigger an STS
        // refresh. InvalidToken/TokenRefreshRequired mean the creds are bad in
        // a way refreshing won't fix; AccessDenied means policy, not expiry;
        // the others are transient SDK concerns handled by retry, not refresh.
        for code in [
            "InvalidToken",
            "TokenRefreshRequired",
            "AccessDenied",
            "SignatureDoesNotMatch",
            "InvalidAccessKeyId",
            "RequestTimeTooSkewed",
            "SlowDown",
            "InternalError",
            "NoSuchKey",
        ] {
            assert!(
                !is_expired_token_error(&s3_error_with_code(code)),
                "{code} must not trigger STS refresh"
            );
        }
    }

    #[test]
    fn resolve_endpoint_explicit_endpoint_wins_over_regional_flag() {
        // GS-supplied endpoint always wins — FIPS / VPCE / custom must not
        // be silently overridden by the regional flag.
        let stage = s3_stage(Some("https://my-fips.us-east-1.amazonaws.com"), true);
        assert_eq!(
            resolve_s3_endpoint(&stage, false).as_deref(),
            Some("https://my-fips.us-east-1.amazonaws.com")
        );
    }

    #[test]
    fn resolve_endpoint_uses_regional_when_only_flag_set() {
        let stage = s3_stage(None, true);
        assert_eq!(
            resolve_s3_endpoint(&stage, false).as_deref(),
            Some("https://s3.us-east-1.amazonaws.com")
        );
    }

    #[test]
    fn resolve_endpoint_returns_none_when_neither_set() {
        // Falls through to the AWS SDK's default endpoint resolver — we
        // must NOT pre-pin an endpoint, otherwise the SDK can't apply its
        // own `cn-*` / GovCloud handling.
        let stage = s3_stage(None, false);
        assert_eq!(resolve_s3_endpoint(&stage, false), None);
    }

    #[test]
    fn resolve_endpoint_prepends_https_when_scheme_missing() {
        // GS sometimes sends `endPoint` without a scheme (host only).
        // The SDK's `endpoint_url` requires a scheme, so we add `https://`.
        let stage = s3_stage(Some("my-fips.us-east-1.amazonaws.com"), false);
        assert_eq!(
            resolve_s3_endpoint(&stage, false).as_deref(),
            Some("https://my-fips.us-east-1.amazonaws.com")
        );
    }

    #[test]
    fn resolve_endpoint_preserves_http_scheme() {
        // If GS or a test fixture supplies `http://`, we must not double-
        // prefix or upgrade the scheme.
        let stage = s3_stage(Some("http://localhost:9000"), false);
        assert_eq!(
            resolve_s3_endpoint(&stage, false).as_deref(),
            Some("http://localhost:9000")
        );
    }

    // --- Acceleration endpoint resolution ---

    #[test]
    fn resolve_endpoint_uses_accelerate_when_enabled() {
        let stage = s3_stage(None, false);
        assert_eq!(
            resolve_s3_endpoint(&stage, true).as_deref(),
            Some(S3_ACCELERATE_ENDPOINT)
        );
    }

    #[test]
    fn resolve_endpoint_explicit_endpoint_wins_over_accelerate() {
        // Acceleration is incompatible with FIPS / VPCE; the GS-supplied
        // endpoint must still win even if the probe somehow returned true.
        let stage = s3_stage(Some("https://my-fips.us-east-1.amazonaws.com"), false);
        assert_eq!(
            resolve_s3_endpoint(&stage, true).as_deref(),
            Some("https://my-fips.us-east-1.amazonaws.com")
        );
    }

    #[test]
    fn resolve_endpoint_accelerate_wins_over_regional_flag() {
        // When acceleration is enabled, it routes through the global
        // accelerate endpoint regardless of `use_s3_regional_url`.
        let stage = s3_stage(None, true);
        assert_eq!(
            resolve_s3_endpoint(&stage, true).as_deref(),
            Some(S3_ACCELERATE_ENDPOINT)
        );
    }

    #[test]
    fn should_skip_acceleration_probe_for_internal_stage() {
        let mut stage = s3_stage(None, false);
        stage.bucket = "sfc-internal-bucket".to_string();
        assert!(should_skip_acceleration_probe(&stage));
    }

    #[test]
    fn should_skip_acceleration_probe_when_explicit_endpoint_set() {
        // FIPS / VPCE: the probe would be wasted because the endpoint can
        // not be swapped for accelerate even if the bucket has it on.
        let stage = s3_stage(Some("https://my-fips.us-east-1.amazonaws.com"), false);
        assert!(should_skip_acceleration_probe(&stage));
    }

    #[test]
    fn should_not_skip_acceleration_probe_for_external_stage() {
        let stage = s3_stage(None, false);
        assert!(!should_skip_acceleration_probe(&stage));
    }

    #[test]
    fn missing_code_is_not_treated_as_expired_token() {
        assert!(!is_expired_token_error(&s3_error_without_code()));
    }

    // --- creds_unchanged short-circuit ---
    //
    // Compared on `aws_key_id`. A different key id implies a fresh STS
    // rotation from GS; same key id means we're inside the refresher's
    // coalescing window and retrying would loop.

    fn s3_creds(key: &str) -> CloudCredentials {
        CloudCredentials::S3 {
            aws_key_id: key.into(),
            aws_secret_key: "secret".to_string().into(),
            aws_token: Some("token".to_string().into()),
        }
    }

    #[test]
    fn s3_creds_fingerprint_preserves_sts_cache_key() {
        assert_eq!(
            s3_creds_fingerprint(&s3_creds("AKIA1")).as_deref(),
            Some("3d34dfe320119e79244eae97a751d802ceaf9e7992e2fc24bcd0c2f974727fcd")
        );
    }

    // --- aws_key_id helper used by S3StsRefresher's rotation check ---
    //
    // S3StsRefresher compares AWS key ids before/after refresh: a different
    // key id implies a fresh STS rotation from GS, the same key id means
    // we're inside the refresher's coalescing window and retrying would
    // loop. Non-S3 variants intentionally return None so the comparison
    // never deadlocks the retry on Gcs/Azure stages.

    #[test]
    fn aws_key_id_returns_some_for_s3_creds() {
        assert_eq!(aws_key_id(&s3_creds("AKIA1")), Some("AKIA1"));
    }

    #[test]
    fn aws_key_id_returns_none_for_non_s3_variants() {
        let gcs = CloudCredentials::Gcs {
            gcs_access_token: Some("g".to_string().into()),
        };
        let azure = CloudCredentials::Azure {
            sas_token: "a".to_string().into(),
        };
        assert_eq!(aws_key_id(&gcs), None);
        assert_eq!(aws_key_id(&azure), None);
    }

    // --- S3StsRefresher::refresh ---
    //
    // A fake StageInfoRefresher records call counts and exposes a mutable
    // cache so tests can simulate "refresh rotated the creds" vs "refresh
    // coalesced and returned the same creds".

    use super::super::types::{StageInfoCache, StageInfoRefreshError, StageInfoSnapshot};
    use crate::refresh::Refresher;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    struct FakeRefresher {
        cache: StageInfoCache,
        next_creds: std::sync::Mutex<Option<CloudCredentials>>,
        refresh_calls: AtomicUsize,
    }

    impl FakeRefresher {
        fn new(initial: CloudCredentials) -> Self {
            Self {
                cache: StageInfoCache::new_with_creds(initial),
                next_creds: std::sync::Mutex::new(None),
                refresh_calls: AtomicUsize::new(0),
            }
        }

        /// Set what the cache will hold after the next `refresh()` call.
        fn arm(&self, creds: CloudCredentials) {
            *self.next_creds.lock().unwrap() = Some(creds);
        }
    }

    impl StageInfoRefresher for FakeRefresher {
        fn refresh(&self, observed: std::time::Instant) -> super::super::types::RefreshFuture<'_> {
            self.refresh_calls.fetch_add(1, AtomicOrdering::SeqCst);
            let next = self.next_creds.lock().unwrap().take();
            if let Some(c) = next {
                self.cache.store(StageInfoSnapshot::creds_only(c));
                // Real coordinator's contract: return the post-store generation.
                let new_gen = self.cache.cached_at();
                return Box::pin(async move { Ok(new_gen) });
            }
            Box::pin(async move { Ok(observed) })
        }

        fn refresh_url(
            &self,
            _current_upload_file: Option<&str>,
        ) -> super::super::types::RefreshFuture<'_> {
            // S3 tests never trigger URL refresh; satisfy the trait minimally.
            Box::pin(async { Ok(std::time::Instant::now()) })
        }

        fn cache(&self) -> &StageInfoCache {
            &self.cache
        }
    }

    /// Identity `map_refresh_err` for tests that don't care about error
    /// translation — keeps the `StageInfoRefreshError` as-is.
    fn identity_map(e: StageInfoRefreshError) -> StageInfoRefreshError {
        e
    }

    #[tokio::test]
    async fn s3_sts_refresher_refresh_returns_true_when_creds_rotate() {
        let fake = FakeRefresher::new(s3_creds("AKIA1"));
        fake.arm(s3_creds("AKIA2"));
        let mut sts_refresher = S3StsRefresher::new(&fake, identity_map);

        let rotated = sts_refresher.refresh().await.unwrap();

        assert!(rotated, "rotation must return true");
        assert_eq!(fake.refresh_calls.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(
            aws_key_id(&fake.cache().snapshot().creds),
            Some("AKIA2"),
            "cache holds rotated creds"
        );
    }

    #[tokio::test]
    async fn s3_sts_refresher_refresh_returns_false_when_creds_unchanged() {
        // FakeRefresher with no `arm()` leaves the cache holding the initial
        // creds — simulating a coalesced peer. S3StsRefresher must return
        // Ok(false) so execute_with_refresh propagates the original error.
        let fake = FakeRefresher::new(s3_creds("AKIA1"));
        let mut sts_refresher = S3StsRefresher::new(&fake, identity_map);

        let rotated = sts_refresher.refresh().await.unwrap();

        assert!(!rotated, "unchanged creds → false (no rotation)");
        assert_eq!(fake.refresh_calls.load(AtomicOrdering::SeqCst), 1);
    }

    #[tokio::test]
    async fn s3_sts_refresher_refresh_returns_true_on_second_rotation() {
        // Two successive rotations: both must return true.
        let fake = FakeRefresher::new(s3_creds("AKIA1"));
        fake.arm(s3_creds("AKIA2"));
        let mut sts_refresher = S3StsRefresher::new(&fake, identity_map);

        let rotated1 = sts_refresher.refresh().await.unwrap();
        assert!(rotated1, "first rotation returns true");

        // Arm a second rotation.
        fake.arm(s3_creds("AKIA3"));
        let rotated2 = sts_refresher.refresh().await.unwrap();
        assert!(rotated2, "second rotation returns true");
    }

    // The SigV4 payload hash is set inside aws-sigv4 and only appears on the
    // wire, so wiremock at the HTTP layer is the only place it's observable.

    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn assert_put_sends_unsigned_payload(prepared: PreparedUpload) {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();

        Mock::given(method("PUT"))
            .and(header("x-amz-content-sha256", "UNSIGNED-PAYLOAD"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock)
            .await;

        // overwrite=true, skip_upload_on_content_match=false skips the HEAD probe.
        upload_to_s3_or_skip(
            prepared,
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload should succeed against the mock");
    }

    // SSE and CSE bodies are sent as plain `UNSIGNED-PAYLOAD` PUTs (no aws-chunked
    // CRC32 trailer); see the multichunk and encrypted wire-contract tests below.
    #[tokio::test(flavor = "multi_thread")]
    async fn put_object_sends_unsigned_payload_for_unencrypted_upload() {
        assert_put_sends_unsigned_payload(PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(
                b"hello world",
            )),
            digest: "0".repeat(64),
            cse: None,
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn put_object_omits_content_encoding() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock)
            .await;

        let digest = "0".repeat(64);
        upload_to_s3_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(
                    b"hello world",
                )),
                digest: digest.clone(),
                cse: None,
            },
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &base_policy(),
            MultipartParams::default(),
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
        assert_eq!(
            put.headers
                .get("x-amz-meta-sfc-digest")
                .and_then(|v| v.to_str().ok()),
            Some(digest.as_str()),
            "sfc-digest metadata must still be present"
        );
        assert!(
            put.headers.get("content-encoding").is_none(),
            "Content-Encoding must be absent on S3 PUT (got {:?})",
            put.headers.get("content-encoding")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn put_object_streams_multichunk_sse_file_without_checksum_trailer() {
        use std::io::Write;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use wiremock::Request;

        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        let transfer = TransferOp::isolated_for_tests();
        tmp.write_all(&vec![b'x'; 100 * 1024]).unwrap(); // >64 KiB → multiple body frames
        tmp.flush().unwrap();
        let path = tmp.path().to_path_buf();

        let seen_crc32_trailer = Arc::new(AtomicBool::new(false));
        let seen_unsigned_payload = Arc::new(AtomicBool::new(false));
        let crc32_c = seen_crc32_trailer.clone();
        let unsigned_c = seen_unsigned_payload.clone();

        let mock = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .respond_with(move |req: &Request| {
                crc32_c.store(
                    req.headers
                        .get("x-amz-trailer")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v.contains("x-amz-checksum-crc32")),
                    Ordering::SeqCst,
                );
                unsigned_c.store(
                    req.headers
                        .get("x-amz-content-sha256")
                        .and_then(|v| v.to_str().ok())
                        == Some("UNSIGNED-PAYLOAD"),
                    Ordering::SeqCst,
                );
                ResponseTemplate::new(200)
            })
            .expect(1)
            .mount(&mock)
            .await;

        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            upload_to_s3_or_skip(
                PreparedUpload {
                    source: crate::file_manager::types::PreparedSource::Path(path),
                    digest: "0".repeat(64),
                    cse: None,
                },
                &mp_stage(mock.uri()),
                "f.dat",
                true,
                false,
                &base_policy(),
                MultipartParams::default(),
                TransferCtx::default(),
                &transfer,
            ),
        )
        .await
        .expect("multi-chunk SSE upload hung")
        .expect("multi-chunk SSE file upload should succeed against the mock");

        assert!(
            seen_unsigned_payload.load(Ordering::SeqCst),
            "the streamed body must use plain UNSIGNED-PAYLOAD (no aws-chunked checksum framing)",
        );
        assert!(
            !seen_crc32_trailer.load(Ordering::SeqCst),
            "PUT must not carry an x-amz-checksum-crc32 trailer",
        );
    }

    // Pins the wire contract for the lazy encrypting `SdkBody`: plain
    // `UNSIGNED-PAYLOAD` with `Content-Length` set from the analytic ciphertext
    // length — matching libsnowflakeclient, not the SDK default aws-chunked CRC32.
    #[tokio::test(flavor = "multi_thread")]
    async fn put_object_encrypted_streams_without_checksum_trailer() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use wiremock::Request;

        let plaintext = b"client-side-encrypted S3 upload body".to_vec();
        let transfer = TransferOp::isolated_for_tests();
        let material = crate::file_manager::types::EncryptionMaterial {
            query_stage_master_key: crate::sensitive::SensitiveString::from(
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [0u8; 32]),
            ),
            query_id: "q".to_string(),
            smk_id: "1".to_string(),
        };
        let (encryptor, encryption_metadata) =
            super::super::encryption::build_encryptor(&material, plaintext.len() as i64).unwrap();
        let expected_len = encryptor.cipher_len() as u64;

        let mock = MockServer::builder().start().await;
        let seen_content_length = Arc::new(AtomicU64::new(u64::MAX));
        let seen_crc32_trailer = Arc::new(AtomicBool::new(false));
        let seen_unsigned_payload = Arc::new(AtomicBool::new(false));
        let seen_content_length_c = seen_content_length.clone();
        let seen_crc32_trailer_c = seen_crc32_trailer.clone();
        let seen_unsigned_payload_c = seen_unsigned_payload.clone();
        Mock::given(method("PUT"))
            .respond_with(move |req: &Request| {
                if let Some(len) = req
                    .headers
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    seen_content_length_c.store(len, Ordering::SeqCst);
                }
                let crc32 = req
                    .headers
                    .get("x-amz-trailer")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.contains("x-amz-checksum-crc32"));
                seen_crc32_trailer_c.store(crc32, Ordering::SeqCst);
                let unsigned = req
                    .headers
                    .get("x-amz-content-sha256")
                    .and_then(|v| v.to_str().ok())
                    == Some("UNSIGNED-PAYLOAD");
                seen_unsigned_payload_c.store(unsigned, Ordering::SeqCst);
                ResponseTemplate::new(200)
            })
            .expect(1)
            .mount(&mock)
            .await;

        upload_to_s3_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(plaintext.into()),
                digest: "0".repeat(64),
                cse: Some(crate::file_manager::types::CseParams {
                    metadata: encryption_metadata,
                    encryptor,
                }),
            },
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("encrypted S3 upload should succeed against the mock");

        assert_eq!(
            seen_content_length.load(Ordering::SeqCst),
            expected_len,
            "Content-Length must equal the analytic ciphertext length",
        );
        assert!(
            !seen_crc32_trailer.load(Ordering::SeqCst),
            "PUT must not carry an x-amz-checksum-crc32 trailer",
        );
        assert!(
            seen_unsigned_payload.load(Ordering::SeqCst),
            "the CSE body must use plain UNSIGNED-PAYLOAD",
        );
    }

    // Mirrors SNOW-4219220 in libsnowflakeclient, where a non-seekable
    // streambuf meant a C-SDK-internal retry resent an empty single-part PUT
    // body. Here the SDK owns the retry (`to_aws_retry_config`), and
    // `put_object`'s SSE-from-path body hands it `ByteStream::read_from`,
    // documented above as "retryable"; this pins that claim down against a
    // transient 500 that forces the SDK to actually replay the body.
    #[tokio::test(flavor = "multi_thread")]
    async fn put_object_retries_transient_5xx_and_replays_full_body() {
        use std::io::Write;

        let payload = vec![b'q'; 80 * 1024];
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(&payload).unwrap();
        tmp.flush().unwrap();
        let file_path = tmp.path().to_path_buf();

        let mock = MockServer::builder().start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_response = calls.clone();
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(move |_: &Request| {
                if calls_for_response.fetch_add(1, MpOrdering::SeqCst) == 0 {
                    ResponseTemplate::new(500).set_body_raw(
                        "<Error><Code>InternalError</Code></Error>",
                        "application/xml",
                    )
                } else {
                    ResponseTemplate::new(200)
                }
            })
            .expect(2)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Path(file_path),
                digest: "0".repeat(64),
                cse: None,
            },
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &zero_backoff_policy_with_attempts(2),
            MultipartParams::default(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("the SDK should retry the transient 500 and the upload should succeed");

        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(
            calls.load(MpOrdering::SeqCst),
            2,
            "the SDK must retry the PUT once internally"
        );

        let requests = mock
            .received_requests()
            .await
            .expect("wiremock should retain received requests");
        let puts: Vec<_> = requests
            .iter()
            .filter(|r| r.method.as_str() == "PUT")
            .collect();
        assert_eq!(puts.len(), 2, "exactly one SDK-internal retry expected");
        assert_eq!(
            puts[1].body, payload,
            "the retried PUT must resend the full original body, not an empty or truncated one"
        );
    }

    // --- Pre-upload HEAD probe and skip-decision (wiremock) ---
    //
    // Contract: HEAD is issued only when at least one skip branch could fire
    // (`!overwrite || skip_upload_on_content_match`), and the skip is keyed
    // on either remote existence or remote-vs-local digest equality via the
    // shared `classify_pre_upload_skip` (see `file_manager::mod` tests for
    // the decision-in-isolation coverage that bypasses this HEAD-elision).
    // Mirrors the equivalent Azure scenarios in `azure_transfer.rs`.

    /// Mount a HEAD responder and a PUT responder with a usage expectation,
    /// mirroring the GCS test helper. Both are path-anchored to the object
    /// under `mp_stage` (`/test-bucket/prefix/f.dat`) so stray requests from
    /// concurrent multi-threaded tests can't satisfy the expectation.
    async fn mount_head_and_put(
        server: &MockServer,
        head_response: ResponseTemplate,
        expected_puts: u64,
    ) {
        Mock::given(method("HEAD"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(head_response)
            .mount(server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(ResponseTemplate::new(200))
            .expect(expected_puts)
            .mount(server)
            .await;
    }

    /// Scenario 1: existence-only branch — `!overwrite && exists` returns
    /// `Skipped` without issuing a PUT.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_when_overwrite_false_and_object_exists() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(&mock, ResponseTemplate::new(200), 0).await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// If a concurrent writer creates the object after HEAD returns 404, the
    /// conditional `PutObject` must preserve it and report the same public
    /// `Skipped` outcome as the HEAD short-circuit.
    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_put_object_maps_toctou_412_to_skipped() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .and(header("If-None-Match", "*"))
            .respond_with(ResponseTemplate::new(412).set_body_raw(
                "<Error><Code>PreconditionFailed</Code><Message>exists</Message></Error>",
                "application/xml",
            ))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a conditional PutObject conflict is a normal skip");

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_put_object_retries_409_then_succeeds() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_response = calls.clone();
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .and(header("If-None-Match", "*"))
            .respond_with(move |_: &Request| {
                if calls_for_response.fetch_add(1, MpOrdering::SeqCst) == 0 {
                    ResponseTemplate::new(409).set_body_raw(
                        "<Error><Code>ConditionalRequestConflict</Code></Error>",
                        "application/xml",
                    )
                } else {
                    ResponseTemplate::new(200)
                }
            })
            .expect(2)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &zero_backoff_policy_with_attempts(2),
            MultipartParams::default(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a transient conditional conflict should retry successfully");

        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(calls.load(MpOrdering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_put_object_retries_409_then_maps_412_to_skipped() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_response = calls.clone();
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .and(header("If-None-Match", "*"))
            .respond_with(move |_: &Request| {
                let (status, code) = if calls_for_response.fetch_add(1, MpOrdering::SeqCst) == 0 {
                    (409, "ConditionalRequestConflict")
                } else {
                    (412, "PreconditionFailed")
                };
                ResponseTemplate::new(status).set_body_raw(
                    format!("<Error><Code>{code}</Code></Error>"),
                    "application/xml",
                )
            })
            .expect(2)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &zero_backoff_policy_with_attempts(2),
            MultipartParams::default(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a retry that discovers an existing object should skip");

        assert_eq!(status, UploadStatus::Skipped);
        assert_eq!(calls.load(MpOrdering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn conditional_conflict_retries_use_dedicated_attempt_cap() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/test-bucket/prefix/f.dat"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_response = calls.clone();
        Mock::given(method("PUT"))
            .and(path("/test-bucket/prefix/f.dat"))
            .and(header("If-None-Match", "*"))
            .respond_with(move |_: &Request| {
                calls_for_response.fetch_add(1, MpOrdering::SeqCst);
                ResponseTemplate::new(409).set_body_raw(
                    "<Error><Code>ConditionalRequestConflict</Code></Error>",
                    "application/xml",
                )
            })
            .expect(MAX_CONDITIONAL_CONFLICT_ATTEMPTS as u64)
            .mount(&mock)
            .await;

        let result = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &zero_backoff_policy_with_attempts(99),
            MultipartParams::default(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(result, Err(UploadFileError::S3Upload { .. })),
            "exhausted conditional conflicts must surface the typed upload error, got {result:?}"
        );
        assert_eq!(
            calls.load(MpOrdering::SeqCst),
            MAX_CONDITIONAL_CONFLICT_ATTEMPTS as usize,
            "transport max_attempts must not expand whole-write conflict replays"
        );
    }

    /// Scenario 2: HEAD elision — `overwrite=true && skip_match=false`
    /// proves the driver doesn't waste a round-trip on a HEAD that can't
    /// change the outcome. `Mock::given(method("HEAD")).expect(0)` is the
    /// load-bearing assertion: any HEAD against the mock fails the test.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_head_issued_when_overwrite_true_and_skip_match_false() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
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
            .find(|request| request.method.as_str() == "PUT")
            .expect("the upload should issue one PUT");
        assert!(
            !put.headers.contains_key(reqwest::header::IF_NONE_MATCH),
            "overwrite=true must not attach If-None-Match"
        );
    }

    /// Scenario 3: content-match branch — when the remote `sfc-digest`
    /// metadata equals the local digest, the upload is skipped.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_when_overwrite_true_and_skip_match_true_and_digests_match() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(
            &mock,
            ResponseTemplate::new(200).insert_header("x-amz-meta-sfc-digest", "matching-digest"),
            0,
        )
        .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("matching-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// Scenario 4: content-mismatch — same flags as scenario 3, but the
    /// remote `sfc-digest` differs from the local one. Different content
    /// cannot be skipped over; upload must proceed.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_overwrite_true_and_skip_match_true_and_digests_differ() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(
            &mock,
            ResponseTemplate::new(200).insert_header("x-amz-meta-sfc-digest", "remote-digest"),
            1,
        )
        .await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Scenario 5: 404 on HEAD — object doesn't exist. Even with the flag
    /// on, there is no remote metadata to compare, so the upload runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_skip_match_true_and_head_404() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(&mock, ResponseTemplate::new(404), 1).await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Scenario 6: HEAD returns 200 but the `x-amz-meta-sfc-digest`
    /// user-metadata header is absent — e.g. the object was uploaded by a
    /// tool that doesn't write Snowflake's custom metadata. Cannot compare
    /// digests, so the content-match branch must NOT skip.
    #[tokio::test(flavor = "multi_thread")]
    async fn upload_when_skip_match_true_and_head_200_without_sfc_digest_header() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(&mock, ResponseTemplate::new(200), 1).await;

        let status = upload_to_s3_or_skip(
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// Existence precedence: content-match is *armed* (`skip_match=true`) but
    /// `!overwrite`, so the existence branch must win first and the deliberately
    /// non-matching remote digest is never consulted (a content-match compare
    /// would have proceeded to upload on the mismatch). This is the genuine
    /// "content-match armed but existence still wins" pin; pure-unit precedence
    /// is also covered by `classify_existence_wins_under_no_overwrite`.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_when_overwrite_false_and_object_exists_ignores_digest() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        mount_head_and_put(
            &mock,
            ResponseTemplate::new(200).insert_header("x-amz-meta-sfc-digest", "remote-digest"),
            0,
        )
        .await;

        let status = upload_to_s3_or_skip(
            // Local digest deliberately differs from the remote header — with
            // content-match armed, existence must still win outright under
            // `!overwrite` and the mismatching digest must be ignored.
            prepared_upload_with_digest("local-digest"),
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            MultipartParams::default(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    /// The skip decision gates the multipart branch identically to the
    /// single-PUT branch: a body above the multipart threshold with a
    /// matching remote digest must skip without issuing
    /// `CreateMultipartUpload`.
    ///
    /// Path-anchored to a unique object so stray `UploadPart` from concurrent
    /// multi-thread tests (or MockServer port reuse) cannot trip `expect(0)`,
    /// matching `mount_head_and_put`.
    #[tokio::test(flavor = "multi_thread")]
    async fn skip_on_content_match_also_gates_multipart_branch() {
        const FILE: &str = "skip-mp-content-match.dat";
        const OBJECT_PATH: &str = "/test-bucket/prefix/skip-mp-content-match.dat";

        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        Mock::given(method("HEAD"))
            .and(path(OBJECT_PATH))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-amz-meta-sfc-digest", "matching-digest"),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path(OBJECT_PATH))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(path(OBJECT_PATH))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                7u8;
                9 << 20
            ])),
            digest: "matching-digest".to_string(),
            cse: None,
        };

        let status = upload_to_s3_or_skip(
            prepared,
            &mp_stage(mock.uri()),
            FILE,
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            &base_policy(),
            always_multipart(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("upload-or-skip should succeed");
        assert_eq!(status, UploadStatus::Skipped);
    }

    // --- Acceleration probe (wiremock) ---

    use wiremock::matchers::query_param;

    async fn build_probe_client_against(uri: &str) -> S3Client {
        let creds = Credentials::new(
            "AKIA-TEST",
            "secret",
            Some("token".to_string()),
            None,
            "test",
        );
        let config = aws_config::defaults(BehaviorVersion::latest())
            .credentials_provider(creds)
            .region(Region::new("us-east-1"))
            .http_client(crate::tls::aws_http_client::reqwest_aws_http_client(
                crate::tls::aws_http_client::AwsSdkReqwestClient::with_default_tls(
                    crate::tls::RootStoreProvider::new(),
                )
                .await
                .expect("default-TLS SDK client must build"),
            ))
            .load()
            .await;
        build_s3_client(&config, Some(uri.to_string()))
    }

    async fn probe_for_test(client: &S3Client, bucket: &str) -> bool {
        let transfer = TransferOp::isolated_for_tests();
        let deadline = Deadline::from_budget(base_policy().max_elapsed);
        let permit = deadline
            .acquire(&transfer, RequestKind::WholeObjectPut)
            .await
            .expect("probe permit");
        match probe_acceleration_enabled(client, bucket, &base_policy(), deadline, &permit).await {
            Ok(enabled) => enabled,
            Err(error) => {
                tracing::debug!("probe_for_test treating error as disabled: {error:?}");
                false
            }
        }
    }

    const ACCELERATE_ENABLED_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<AccelerateConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Status>Enabled</Status></AccelerateConfiguration>"#;

    const ACCELERATE_SUSPENDED_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<AccelerateConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Status>Suspended</Status></AccelerateConfiguration>"#;

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_returns_true_when_status_enabled() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(query_param("accelerate", ""))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(ACCELERATE_ENABLED_XML, "application/xml"),
            )
            .mount(&mock)
            .await;

        let client = build_probe_client_against(&mock.uri()).await;
        assert!(probe_for_test(&client, "probe-enabled-bkt").await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_returns_false_when_status_suspended() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(query_param("accelerate", ""))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(ACCELERATE_SUSPENDED_XML, "application/xml"),
            )
            .mount(&mock)
            .await;

        let client = build_probe_client_against(&mock.uri()).await;
        assert!(!probe_for_test(&client, "probe-suspended-bkt").await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_returns_false_on_access_denied() {
        // Limited stage credentials may lack `s3:GetAccelerateConfiguration`.
        // Treat that as "not accelerated" rather than failing the upload.
        let mock = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(query_param("accelerate", ""))
            .respond_with(ResponseTemplate::new(403))
            .mount(&mock)
            .await;

        let client = build_probe_client_against(&mock.uri()).await;
        assert!(!probe_for_test(&client, "probe-denied-bkt").await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_result_is_cached_per_bucket() {
        // The mock expects exactly one call; a second `cached_acceleration`
        // hit must short-circuit without issuing another probe.
        let mock = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(query_param("accelerate", ""))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(ACCELERATE_ENABLED_XML, "application/xml"),
            )
            .expect(1)
            .mount(&mock)
            .await;

        // Unique per test, so the process-global cache doesn't collide
        // with anything else running in parallel.
        let bucket = "probe-cache-bkt-isolated";

        let client = build_probe_client_against(&mock.uri()).await;
        let probed = probe_for_test(&client, bucket).await;
        store_acceleration(bucket, probed);

        // Subsequent resolutions read the cache and never reach the mock.
        assert_eq!(cached_acceleration(bucket), Some(true));
    }

    #[test]
    fn cached_acceleration_returns_none_for_unknown_bucket() {
        // Unique name avoids collisions with any cache entries other tests
        // (or future tests) might leave behind in this process-global map.
        assert_eq!(cached_acceleration("never-stored-bkt-fc8a4f"), None);
    }

    // --- Multipart upload / ranged download (wiremock) ---

    use std::sync::Arc;
    use std::sync::atomic::Ordering as MpOrdering;
    use wiremock::Request;

    const CREATE_MP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>test-bucket</Bucket><Key>prefix/f.dat</Key><UploadId>test-upload-id</UploadId></InitiateMultipartUploadResult>"#;

    const COMPLETE_MP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Location>http://example/f.dat</Location><Bucket>test-bucket</Bucket><Key>prefix/f.dat</Key><ETag>"final-etag"</ETag></CompleteMultipartUploadResult>"#;

    const EXPIRED_TOKEN_XML: &str = "<Error><Code>ExpiredToken</Code></Error>";

    fn mp_stage(uri: String) -> StageInfo {
        StageInfo {
            location_type: crate::file_manager::types::LocationType::S3,
            bucket: "test-bucket".to_string(),
            key_prefix: "prefix/".to_string(),
            region: "us-east-1".to_string(),
            creds: s3_creds("AKIA-TEST"),
            endpoint: Some(uri),
            presigned_url: None,
            use_virtual_url: false,
            use_regional_url: false,
            use_s3_regional_url: false,
            storage_account: None,
            transport: crate::file_manager::StageTransport {
                tls_config: crate::tls::config::TlsConfig::default(),
                crl_manager: crate::crl::CrlManager::new().connection_crl(),
                root_store_provider: crate::tls::RootStoreProvider::new(),
                proxy_config: crate::tls::config::ProxyConfig::default(),
                transfer: crate::governor::Governor::new().register_command(1),
            },
        }
    }

    /// `MultipartParams` with a 1-byte threshold so any non-empty body takes
    /// the multipart path, at the resolved concurrency.
    fn always_multipart() -> MultipartParams {
        MultipartParams {
            upload_part_size: MultipartConfig::S3.default_part,
            ..MultipartParams::from_server(Some(1), Some(4))
        }
    }

    fn mp_prepared(body: Bytes) -> PreparedUpload {
        PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(body),
            digest: "0".repeat(64),
            cse: None,
        }
    }

    fn xml_ok(body: &'static str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body, "application/xml")
    }

    fn expired_token() -> ResponseTemplate {
        ResponseTemplate::new(400).set_body_raw(EXPIRED_TOKEN_XML, "application/xml")
    }

    fn part_number(req: &Request) -> Option<u32> {
        req.url
            .query_pairs()
            .find(|(key, _)| key == "partNumber")
            .and_then(|(_, value)| value.parse().ok())
    }

    async fn mount_create_counted(
        mock: &MockServer,
        creates: &Arc<AtomicUsize>,
        respond: impl Fn(usize) -> ResponseTemplate + Send + Sync + 'static,
    ) {
        let creates = creates.clone();
        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(move |_: &Request| {
                let n = creates.fetch_add(1, MpOrdering::SeqCst);
                respond(n)
            })
            .mount(mock)
            .await;
    }

    /// A 20 MiB SSE body splits into three S3 parts (8 + 8 + 4 MiB) at the
    /// default 8 MiB chunk size, exercising the create → parallel UploadPart →
    /// complete sequence end to end.
    ///
    /// Assert unique `partNumber`s, not raw PUT hits: macos-arm CI has recorded
    /// four wiremock PUTs while the uploader still issued parts 1..=3
    /// (SNOW-4183561). Extra hits are HTTP-layer, not a fourth planned part.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_upload_runs_create_parts_complete() {
        let mock = MockServer::builder().start().await;
        let transfer = crate::governor::Governor::new().register_command(1);

        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200).set_body_raw(CREATE_MP_XML, "application/xml"))
            .expect(1)
            .mount(&mock)
            .await;

        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |req: &Request| {
                let n = part_number(req).unwrap_or(0);
                ResponseTemplate::new(200).insert_header("ETag", format!("\"etag-{n}\"").as_str())
            })
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(COMPLETE_MP_XML, "application/xml"),
            )
            .expect(1)
            .mount(&mock)
            .await;

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                7u8;
                20 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        upload_to_s3_or_skip(
            prepared,
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &base_policy_with_attempts(1),
            always_multipart(),
            TransferCtx::default(),
            &transfer,
        )
        .await
        .expect("multipart upload should succeed against the mock");

        let requests = mock
            .received_requests()
            .await
            .expect("wiremock should retain multipart requests");
        let mut by_part: HashMap<Option<u32>, u32> = HashMap::new();
        for put in requests
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
        {
            *by_part.entry(part_number(put)).or_insert(0) += 1;
        }
        let mut numbers: Vec<u32> = by_part.keys().copied().flatten().collect();
        numbers.sort_unstable();
        assert_eq!(
            numbers,
            vec![1, 2, 3],
            "20 MiB / 8 MiB chunk must upload partNumbers 1..=3 (wire PUTs by part: {by_part:?})"
        );
        let completion = requests
            .iter()
            .find(|request| {
                request.method.as_str() == "POST"
                    && request
                        .url
                        .query_pairs()
                        .any(|(key, value)| key == "uploadId" && value == "test-upload-id")
            })
            .expect("multipart upload should issue CompleteMultipartUpload");
        assert!(
            !completion
                .headers
                .contains_key(reqwest::header::IF_NONE_MATCH),
            "overwrite=true must leave CompleteMultipartUpload unconditional"
        );
    }

    /// `CompleteMultipartUpload` is the atomic visibility point for multipart
    /// uploads. A 412 there must abort the uncommitted upload and preserve the
    /// existing object without surfacing an error.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_complete_maps_toctou_412_to_skipped_and_aborts() {
        let mock = MockServer::builder().start().await;

        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200).set_body_raw(CREATE_MP_XML, "application/xml"))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"etag-1\""))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .and(header("If-None-Match", "*"))
            .respond_with(ResponseTemplate::new(412).set_body_raw(
                "<Error><Code>PreconditionFailed</Code><Message>exists</Message></Error>",
                "application/xml",
            ))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(b"x")),
                digest: "local-digest".to_string(),
                cse: None,
            },
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &base_policy_with_attempts(1),
            always_multipart(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a conditional multipart completion conflict is a normal skip");

        assert_eq!(status, UploadStatus::Skipped);
    }

    /// A 409 at CompleteMultipartUpload requires restarting from
    /// CreateMultipartUpload. The failed upload is aborted before the retry.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_complete_409_aborts_and_restarts_the_upload() {
        let mock = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200).set_body_raw(CREATE_MP_XML, "application/xml"))
            .expect(2)
            .mount(&mock)
            .await;
        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"etag-1\""))
            .expect(2)
            .mount(&mock)
            .await;

        let completion_calls = Arc::new(AtomicUsize::new(0));
        let completion_calls_for_response = completion_calls.clone();
        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .and(header("If-None-Match", "*"))
            .respond_with(move |_: &Request| {
                if completion_calls_for_response.fetch_add(1, MpOrdering::SeqCst) == 0 {
                    ResponseTemplate::new(409).set_body_raw(
                        "<Error><Code>ConditionalRequestConflict</Code></Error>",
                        "application/xml",
                    )
                } else {
                    ResponseTemplate::new(200).set_body_raw(COMPLETE_MP_XML, "application/xml")
                }
            })
            .expect(2)
            .mount(&mock)
            .await;
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock)
            .await;

        let status = upload_to_s3_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(b"x")),
                digest: "local-digest".to_string(),
                cse: None,
            },
            &mp_stage(mock.uri()),
            "f.dat",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            &zero_backoff_policy_with_attempts(2),
            always_multipart(),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("multipart conflict should abort and restart successfully");

        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(completion_calls.load(MpOrdering::SeqCst), 2);
    }

    /// When a part upload fails, the whole multipart upload must be aborted
    /// (`AbortMultipartUpload`) before the error propagates — the fix for the
    /// libsnowflakeclient `// TODO abort` orphan-cost gap.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_upload_aborts_on_part_failure() {
        let mock = MockServer::builder().start().await;
        let transfer = TransferOp::isolated_for_tests();
        let aborts = Arc::new(AtomicUsize::new(0));

        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200).set_body_raw(CREATE_MP_XML, "application/xml"))
            .mount(&mock)
            .await;

        // Every part fails with a non-retryable 400.
        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(400).set_body_string("nope"))
            .mount(&mock)
            .await;

        let aborts_c = aborts.clone();
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |_: &Request| {
                aborts_c.fetch_add(1, MpOrdering::SeqCst);
                ResponseTemplate::new(204)
            })
            .mount(&mock)
            .await;

        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                7u8;
                9 << 20
            ])),
            digest: "0".repeat(64),
            cse: None,
        };

        let result = upload_to_s3_or_skip(
            prepared,
            &mp_stage(mock.uri()),
            "f.dat",
            true,
            false,
            &base_policy_with_attempts(1), // single attempt: fail fast, no SDK retry storm
            always_multipart(),
            TransferCtx::default(),
            &transfer,
        )
        .await;

        assert!(result.is_err(), "a failing part must fail the upload");
        assert_eq!(
            aborts.load(MpOrdering::SeqCst),
            1,
            "the multipart upload must be aborted exactly once on failure"
        );
    }

    /// An `ExpiredToken` on one `UploadPart` rotates credentials and retries
    /// just that part against the same `upload_id`.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_expired_token_on_one_part_resends_only_that_part() {
        let mock = MockServer::builder().start().await;
        let creates = Arc::new(AtomicUsize::new(0));
        let parts = Arc::new(AtomicUsize::new(0));
        let aborts = Arc::new(AtomicUsize::new(0));

        mount_create_counted(&mock, &creates, |_| xml_ok(CREATE_MP_XML)).await;

        let parts_c = parts.clone();
        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |_: &Request| {
                let n = parts_c.fetch_add(1, MpOrdering::SeqCst);
                if n == 0 {
                    expired_token()
                } else {
                    ResponseTemplate::new(200)
                        .insert_header("ETag", format!("\"etag-{n}\"").as_str())
                }
            })
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(xml_ok(COMPLETE_MP_XML))
            .expect(1)
            .mount(&mock)
            .await;

        let aborts_c = aborts.clone();
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |_: &Request| {
                aborts_c.fetch_add(1, MpOrdering::SeqCst);
                ResponseTemplate::new(204)
            })
            .mount(&mock)
            .await;

        let stage = mp_stage(mock.uri());
        let fake = FakeRefresher::new(stage.creds.clone());
        fake.arm(s3_creds("AKIA-ROTATED"));

        let status = upload_to_s3_or_skip(
            mp_prepared(Bytes::from(vec![7u8; 9 << 20])),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            &base_policy_with_attempts(1),
            always_multipart(),
            TransferCtx::with_refresher(&fake),
            &crate::governor::Governor::new().register_command(1),
        )
        .await
        .expect("an expired token on one part must resume that part");

        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(
            fake.refresh_calls.load(AtomicOrdering::SeqCst),
            1,
            "exactly one rotation for the single expired part"
        );
        assert_eq!(
            creates.load(MpOrdering::SeqCst),
            1,
            "resuming a part must not create a second multipart upload"
        );
        assert_eq!(
            parts.load(MpOrdering::SeqCst),
            3,
            "the expired part is re-sent once and the other part is not re-sent"
        );
        assert_eq!(
            aborts.load(MpOrdering::SeqCst),
            0,
            "a recovered part expiry is not a failure, so nothing is aborted"
        );

        // Parts upload concurrently, so PUT arrival order doesn't line up with
        // part number — group by `partNumber` instead of by position.
        let puts: Vec<_> = mock
            .received_requests()
            .await
            .expect("wiremock should retain multipart requests")
            .into_iter()
            .filter(|r| r.method.as_str() == "PUT")
            .collect();
        let mut by_part: std::collections::HashMap<Option<u32>, u32> =
            std::collections::HashMap::new();
        for put in &puts {
            *by_part.entry(part_number(put)).or_insert(0) += 1;
        }
        assert_eq!(
            by_part.values().filter(|&&count| count == 2).count(),
            1,
            "exactly one partNumber must be sent twice — the expired-token part and its retry, got {by_part:?}"
        );
        assert_eq!(
            by_part.values().filter(|&&count| count == 1).count(),
            1,
            "the other part must be sent exactly once, not re-sent, got {by_part:?}"
        );
    }

    /// A leftover `ExpiredToken` after the refresher declines is terminal for
    /// this `upload_id` — it must not recreate the multipart upload.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_leftover_expired_token_does_not_recreate_upload() {
        let mock = MockServer::builder().start().await;
        let creates = Arc::new(AtomicUsize::new(0));
        let abort_auth = Arc::new(std::sync::Mutex::new(String::new()));

        mount_create_counted(&mock, &creates, |_| xml_ok(CREATE_MP_XML)).await;

        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"etag-1\""))
            .expect(1)
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(expired_token())
            .mount(&mock)
            .await;

        let abort_auth_c = abort_auth.clone();
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |req: &Request| {
                if let Some(v) = req.headers.get("authorization") {
                    *abort_auth_c.lock().unwrap() = v.to_str().unwrap_or("").to_string();
                }
                ResponseTemplate::new(204)
            })
            .expect(1)
            .mount(&mock)
            .await;

        let stage = mp_stage(mock.uri());
        let fake = FakeRefresher::new(stage.creds.clone());
        fake.arm(s3_creds("AKIA-ROTATED"));

        let error = upload_to_s3_or_skip(
            mp_prepared(Bytes::from_static(b"x")),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            &base_policy_with_attempts(1),
            always_multipart(),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect_err("a leftover complete expiry with no further rotation is terminal");

        assert!(
            matches!(error, UploadFileError::S3MultipartComplete { .. }),
            "exhausted complete expiry still surfaces as a complete failure, got {error:?}"
        );
        assert_eq!(
            fake.refresh_calls.load(AtomicOrdering::SeqCst),
            2,
            "complete expires, rotates, retries, then is declined"
        );
        assert_eq!(
            creates.load(MpOrdering::SeqCst),
            1,
            "leftover expiry must not recreate the multipart upload"
        );
        let abort_auth = abort_auth.lock().unwrap();
        assert!(
            abort_auth.contains("AKIA-ROTATED"),
            "abort must re-sign with rotated creds, got {abort_auth}"
        );
    }

    /// `CreateMultipartUpload` `ExpiredToken` still belongs to the outer
    /// per-file loop.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_expired_token_on_create_restarts_upload() {
        let mock = MockServer::builder().start().await;
        let creates = Arc::new(AtomicUsize::new(0));

        mount_create_counted(&mock, &creates, |n| {
            if n == 0 {
                expired_token()
            } else {
                xml_ok(CREATE_MP_XML)
            }
        })
        .await;

        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"etag-1\""))
            .expect(1)
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(xml_ok(COMPLETE_MP_XML))
            .expect(1)
            .mount(&mock)
            .await;

        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock)
            .await;

        let stage = mp_stage(mock.uri());
        let fake = FakeRefresher::new(stage.creds.clone());
        fake.arm(s3_creds("AKIA-ROTATED"));

        let status = upload_to_s3_or_skip(
            mp_prepared(Bytes::from_static(b"x")),
            &stage,
            "f.dat",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            &base_policy_with_attempts(1),
            always_multipart(),
            TransferCtx::with_refresher(&fake),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("an expired token on create must restart the upload");

        assert_eq!(status, UploadStatus::Uploaded);
        assert_eq!(
            fake.refresh_calls.load(AtomicOrdering::SeqCst),
            1,
            "exactly one rotation for the create expiry"
        );
        assert_eq!(
            creates.load(MpOrdering::SeqCst),
            2,
            "create expiry retries via the outer file loop"
        );
    }

    /// Cancellation must abort the upload too — see this function's abort discipline.
    /// The failure test above cannot cover it: a cancelled future is dropped, so the
    /// inline abort never runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_multipart_upload_aborts_when_the_operation_is_cancelled() {
        let mock = Arc::new(MockServer::builder().start().await);
        let aborts = Arc::new(AtomicUsize::new(0));
        let mock_for_trigger = Arc::clone(&mock);

        Mock::given(method("POST"))
            .and(query_param("uploads", ""))
            .respond_with(ResponseTemplate::new(200).set_body_raw(CREATE_MP_XML, "application/xml"))
            .mount(&mock)
            .await;

        Mock::given(method("PUT"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(200)
                    .insert_header("etag", "\"part-etag\"")
                    .set_delay(Duration::from_secs(30))
            })
            .mount(&mock)
            .await;

        let aborts_c = aborts.clone();
        Mock::given(method("DELETE"))
            .and(query_param("uploadId", "test-upload-id"))
            .respond_with(move |_: &Request| {
                aborts_c.fetch_add(1, MpOrdering::SeqCst);
                ResponseTemplate::new(204)
            })
            .mount(&mock)
            .await;

        let stage = mp_stage(mock.uri());
        let policy = base_policy();
        let trigger = async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let started = mock_for_trigger
                        .received_requests()
                        .await
                        .unwrap_or_default()
                        .iter()
                        .any(|request| request.method.as_str() == "PUT");
                    if started {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("UploadPart PUT should start before cancellation");
        };

        let outcome = crate::apis::operation_ctx::cancelled_by(trigger, |scope| {
            // Boxed to keep this large future off the frame — see clippy.toml.
            Box::pin(async move {
                let prepared = PreparedUpload {
                    source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                    7u8;
                    20 << 20
                ])),
                    digest: "0".repeat(64),
                    cse: None,
                };
                upload_to_s3_or_skip(
                    prepared,
                    &stage,
                    "f.dat",
                    true,
                    false,
                    &policy,
                    always_multipart(),
                    TransferCtx::new(None, Some(&scope)),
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
        assert_eq!(
            aborts.load(MpOrdering::SeqCst),
            1,
            "cancellation must abort the multipart upload exactly once"
        );
    }

    /// A blob above the threshold is fetched with a ranged GET into a tempfile
    /// and re-read byte-for-byte through `S3DownloadBody::into_reader`.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_ranged_download_reassembles_object() {
        use std::io::Read as _;

        let payload = b"hello ranged multipart world".to_vec();
        let mock = MockServer::builder().start().await;

        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", payload.len().to_string()),
            )
            .mount(&mock)
            .await;

        // The single range [0, len-1] returns the whole payload.
        let body = payload.clone();
        Mock::given(method("GET"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&mock)
            .await;

        let spill = tempfile::tempdir().unwrap();
        let download = download_from_s3(
            &mp_stage(mock.uri()),
            "f.dat",
            &base_policy(),
            always_multipart(),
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

        assert_eq!(download.cloud_byte_count, payload.len() as i64);
        assert!(
            matches!(
                download.body,
                S3DownloadBody::Spilled(cloud_http::CloudSpilledBody::Temp(_))
            ),
            "above-threshold download must spill to a tempfile"
        );

        let mut reader = download.body.into_reader().unwrap();
        let mut got = Vec::new();
        reader.read_to_end(&mut got).unwrap();
        assert_eq!(got, payload, "reassembled ciphertext must match the object");
    }

    /// `PARALLEL=1` holds one file permit for HEAD; ranged GETs must not wait
    /// on that same slot. Times out if the file permit is still held.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_ranged_download_with_command_parallel_one_does_not_stall() {
        let payload = b"ranged under spawn-gate size 1".to_vec();
        let mock = MockServer::builder().start().await;

        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", payload.len().to_string()),
            )
            .mount(&mock)
            .await;
        let body = payload.clone();
        Mock::given(method("GET"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&mock)
            .await;

        let spill = tempfile::tempdir().unwrap();
        let transfer = Governor::new().register_command(1);
        let download = tokio::time::timeout(
            Duration::from_secs(5),
            download_from_s3(
                &mp_stage(mock.uri()),
                "f.dat",
                &base_policy(),
                always_multipart(),
                false,
                cloud_http::CloudSpillTarget::Temp {
                    dir: spill.path(),
                    cleanup: None,
                },
                TransferCtx::default(),
                &transfer,
            ),
        )
        .await
        .expect("ranged GET must not wait for a file permit the caller still holds")
        .expect("ranged download should succeed against the mock");

        assert!(matches!(
            download.body,
            S3DownloadBody::Spilled(cloud_http::CloudSpilledBody::Temp(_))
        ));
    }

    /// A non-encrypted ranged download assembles straight into the caller's
    /// `.part` file (no intermediate temp), which the caller renames to the
    /// destination on success.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_ranged_download_assembles_into_part_file() {
        let payload = b"hello ranged straight into dot part".to_vec();
        let mock = MockServer::builder().start().await;

        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-length", payload.len().to_string()),
            )
            .mount(&mock)
            .await;

        let body = payload.clone();
        Mock::given(method("GET"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&mock)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let download = download_from_s3(
            &mp_stage(mock.uri()),
            "f.dat",
            &base_policy(),
            always_multipart(),
            false,
            cloud_http::CloudSpillTarget::Part(&part_path),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("ranged download should succeed against the mock");

        match download.body {
            S3DownloadBody::Spilled(cloud_http::CloudSpilledBody::Part(p)) => {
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

    /// A failed ranged download drains its in-flight writes and removes the
    /// `.part`, so a failure never leaves a partial file behind.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_ranged_download_failure_removes_part_file() {
        let mock = MockServer::builder().start().await;

        // HEAD advertises 32 bytes, but every ranged GET returns a 4-byte body,
        // tripping the Range-honouring length guard and failing the download.
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).insert_header("content-length", "32"))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![0u8; 4]))
            .mount(&mock)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let result = download_from_s3(
            &mp_stage(mock.uri()),
            "f.dat",
            &base_policy_with_attempts(1), // single attempt: fail fast
            always_multipart(),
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

    async fn start_stalled_s3_head_get_server(
        payload: &[u8],
    ) -> (String, Arc<Notify>, Arc<Notify>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stalled HEAD/GET server");
        let address = listener.local_addr().expect("stalled HEAD/GET address");
        let get_headers = Arc::new(Notify::new());
        let release_get_body = Arc::new(Notify::new());
        let payload = payload.to_vec();
        tokio::spawn({
            let get_headers = get_headers.clone();
            let release_get_body = release_get_body.clone();
            let payload = payload.clone();
            async move {
                let (mut head_socket, _) = listener.accept().await.expect("accept HEAD");
                let mut request = vec![0; 4096];
                let read = head_socket.read(&mut request).await.expect("read HEAD");
                assert!(request[..read].starts_with(b"HEAD "));
                head_socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .expect("respond HEAD");
                drop(head_socket);

                let (mut get_socket, _) = listener.accept().await.expect("accept GET");
                let read = get_socket.read(&mut request).await.expect("read GET");
                assert!(request[..read].starts_with(b"GET "));
                get_socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .expect("respond GET headers");
                get_headers.notify_one();
                release_get_body.notified().await;
                get_socket
                    .write_all(&payload)
                    .await
                    .expect("respond GET body");
            }
        });
        (format!("http://{address}"), get_headers, release_get_body)
    }

    /// Cap-1 concurrent PutObject: the second command stays queued until the
    /// first attempt is released.
    #[tokio::test(flavor = "current_thread")]
    async fn s3_put_object_respects_shared_in_flight_cap() {
        use crate::governor::Governor;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::Notify;

        let server = MockServer::builder().start().await;
        let first_entered = Arc::new(Notify::new());
        let first_seen = Arc::new(AtomicBool::new(false));
        let (release_first, first_release) = std::sync::mpsc::channel::<()>();
        let first_release = Arc::new(std::sync::Mutex::new(first_release));
        Mock::given(method("PUT"))
            .respond_with({
                let first_entered = first_entered.clone();
                let first_seen = first_seen.clone();
                move |_req: &Request| {
                    if !first_seen.swap(true, Ordering::SeqCst) {
                        first_entered.notify_one();
                        let _ = first_release.lock().expect("first response gate").recv();
                        ResponseTemplate::new(200)
                    } else {
                        ResponseTemplate::new(200)
                    }
                }
            })
            .expect(2)
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let stage = mp_stage(server.uri());
        let policy = base_policy();

        let upload_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_s3_or_skip(
                    prepared_upload_with_digest("cap-a"),
                    &stage,
                    "a.dat",
                    true,
                    false,
                    &policy,
                    MultipartParams::default(),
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
                upload_to_s3_or_skip(
                    prepared_upload_with_digest("cap-b"),
                    &stage,
                    "b.dat",
                    true,
                    false,
                    &policy,
                    MultipartParams::default(),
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
    async fn s3_put_object_deadline_is_dedicated_variant() {
        use crate::governor::RequestKind;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let holder = governor.register_command(32);
        let blocked = governor.register_command(32);
        let _hold = holder.acquire(RequestKind::WholeObjectPut).await.unwrap();

        let mut policy = base_policy_with_attempts(2);
        policy.max_elapsed = Some(Duration::from_millis(40));
        let result = upload_to_s3_or_skip(
            prepared_upload_with_digest("deadline"),
            &mp_stage(server.uri()),
            "deadline.dat",
            true,
            false,
            &policy,
            MultipartParams::default(),
            TransferCtx::default(),
            &blocked,
        )
        .await;
        assert!(
            matches!(result, Err(UploadFileError::DeadlineExceeded { .. })),
            "expected DeadlineExceeded, got {result:?}"
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "no outbound PUT when admission waits past max_elapsed"
        );
    }

    /// Cap-1 concurrent ranged GetObject: the second range stays queued until
    /// the first range body is fully consumed.
    #[tokio::test(flavor = "current_thread")]
    async fn s3_ranged_get_respects_shared_in_flight_cap() {
        use crate::governor::Governor;

        let (endpoint, first_headers, release_first_body) = start_stalled_206_range_server().await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let stage = mp_stage(endpoint);
        let policy = s3_retry_policy(&base_policy());
        let s3_key = format!("{}f.dat", stage.key_prefix);
        let range = multipart::DownloadRange { start: 0, end: 3 };

        let client_a = {
            let deadline = Deadline::from_budget(policy.max_elapsed);
            let permit = deadline
                .acquire(&op_a, RequestKind::RangedGet)
                .await
                .expect("client A permit");
            create_s3_client(
                &stage,
                SNOWFLAKE_DOWNLOAD_PROVIDER,
                &policy,
                None,
                deadline,
                &permit,
            )
            .await
            .expect("S3 client A")
        };
        let client_b = {
            let deadline = Deadline::from_budget(policy.max_elapsed);
            let permit = deadline
                .acquire(&op_b, RequestKind::RangedGet)
                .await
                .expect("client B permit");
            create_s3_client(
                &stage,
                SNOWFLAKE_DOWNLOAD_PROVIDER,
                &policy,
                None,
                deadline,
                &permit,
            )
            .await
            .expect("S3 client B")
        };

        let get_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            let s3_key = s3_key.clone();
            async move {
                let deadline = Deadline::from_budget(policy.max_elapsed);
                let permit = deadline
                    .acquire(&op_a, RequestKind::RangedGet)
                    .await
                    .expect("range A permit");
                s3_get_range(
                    &client_a, &stage, &s3_key, &range, &policy, deadline, &permit,
                )
                .await
            }
        });
        notified_soon(&first_headers).await;
        assert_eq!(governor.in_flight(), 1);

        let get_b = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            let s3_key = s3_key.clone();
            async move {
                let deadline = Deadline::from_budget(policy.max_elapsed);
                let permit = deadline
                    .acquire(&op_b, RequestKind::RangedGet)
                    .await
                    .expect("range B permit");
                s3_get_range(
                    &client_b, &stage, &s3_key, &range, &policy, deadline, &permit,
                )
                .await
            }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        release_first_body.notify_one();
        get_a.await.expect("join A").expect("range A");
        get_b.await.expect("join B").expect("range B");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    #[tokio::test]
    async fn s3_head_and_put_share_one_permit() {
        use crate::governor::{Governor, RequestKind};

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
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .expect("respond PUT");
            }
        });

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let upload_op = governor.register_command(32);
        let interposed_op = governor.register_command(32);
        let stage = mp_stage(format!("http://{address}"));
        let upload = tokio::spawn(async move {
            upload_to_s3_or_skip(
                prepared_upload_with_digest("head-put"),
                &stage,
                "f.dat",
                false,
                false,
                &base_policy(),
                MultipartParams::default(),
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
        assert_eq!(governor.in_flight(), 1);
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
    async fn s3_head_and_get_share_one_permit() {
        use crate::governor::{Governor, RequestKind};
        use std::io::Read as _;

        const PAYLOAD: &[u8] = b"hello s3";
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
        let stage = mp_stage(format!("http://{address}"));
        let download = tokio::spawn(async move {
            let dl = download_from_s3(
                &stage,
                "f.dat",
                &base_policy(),
                MultipartParams::default(),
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
            let mut got = Vec::new();
            dl.body
                .into_reader()
                .expect("download reader")
                .read_to_end(&mut got)
                .expect("drain download");
            got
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
        assert_eq!(got, PAYLOAD);
        interposed_acquired.notified().await;
        release_interposed.notify_one();
        interposed.await.expect("join interposed");
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn aborting_s3_collected_get_releases_permit() {
        use crate::governor::{Governor, RequestKind};

        const PAYLOAD: &[u8] = b"hello s3";
        let (endpoint, get_headers, release_get_body) =
            start_stalled_s3_head_get_server(PAYLOAD).await;
        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let download_op = governor.register_command(32);
        let waiter_op = governor.register_command(32);
        let stage = mp_stage(endpoint);

        let download = tokio::spawn(async move {
            download_from_s3(
                &stage,
                "f.dat",
                &base_policy(),
                MultipartParams::default(),
                false,
                cloud_http::CloudSpillTarget::Temp {
                    dir: tempfile::tempdir().unwrap().path(),
                    cleanup: None,
                },
                TransferCtx::default(),
                &download_op,
            )
            .await
        });
        get_headers.notified().await;

        let waiter = tokio::spawn(async move {
            waiter_op
                .acquire(RequestKind::WholeObjectGet)
                .await
                .expect("waiter permit")
        });
        wait_until(|| governor.queued() == 1).await;
        download.abort();
        let waiter_permit = waiter.await.expect("join waiter");
        drop(waiter_permit);
        release_get_body.notify_one();
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn s3_collected_get_body_respects_the_absolute_deadline() {
        const PAYLOAD: &[u8] = b"hello s3";
        let (endpoint, get_headers, release_get_body) =
            start_stalled_s3_head_get_server(PAYLOAD).await;
        let stage = mp_stage(endpoint);
        let mut policy = base_policy();
        policy.max_elapsed = Some(Duration::from_secs(5));
        let tempdir = tempfile::tempdir().expect("temp directory");
        let transfer = TransferOp::isolated_for_tests();

        let result = download_from_s3(
            &stage,
            "f.dat",
            &policy,
            MultipartParams::default(),
            false,
            cloud_http::CloudSpillTarget::Temp {
                dir: tempdir.path(),
                cleanup: None,
            },
            TransferCtx::default(),
            &transfer,
        );
        tokio::pin!(result);
        tokio::select! {
            outcome = &mut result => {
                match outcome {
                    Ok(_) => panic!("download succeeded before the server stalled its body"),
                    Err(error) => {
                        panic!("download failed before the server stalled its body: {error:?}")
                    }
                }
            }
            () = get_headers.notified() => {}
        }

        let error = match result.await {
            Ok(_) => panic!("a body that outlives max_elapsed must not succeed"),
            Err(error) => error,
        };
        assert!(
            matches!(error, DownloadFileError::DeadlineExceeded { .. }),
            "expected DeadlineExceeded, got {error:?}"
        );
        release_get_body.notify_one();
    }
}
