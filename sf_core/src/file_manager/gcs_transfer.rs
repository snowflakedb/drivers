use super::cloud_http::{self, CloudStreamingDownload, CseDownloadInfo, UploadRetryAdapter};
use super::multipart::{self, MultipartConfig, MultipartParams};
use super::types::{
    ByteSource, CloudCredentials, DownloadResponse, EncryptedFileMetadata, EncryptionData,
    LocationType, MaterialDescription, PreparedUpload, StageInfo, StageInfoRefreshError,
    StageInfoRefresher, TransferCtx, UploadStatus, build_encryption_metadata_json,
    percent_encode_path,
};
use crate::config::retry::RetryPolicy;
use crate::governor::{AcquireWaitError, Deadline, RequestKind, RequestPermit, TransferOp};
use crate::http::retry::{HttpContext, HttpError, execute_with_retry as http_execute_with_retry};
use crate::log_foreign_error;
use crate::refresh::{Refresher, execute_with_refresh};
use bytes::Bytes;
use reqwest::{Method, StatusCode};
use snafu::{IntoError, Location, OptionExt, ResultExt, Snafu};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

// GCS metadata header names
const GCS_META_SFC_DIGEST: &str = "x-goog-meta-sfc-digest";
const GCS_META_ENCRYPTIONDATA: &str = "x-goog-meta-encryptiondata";
const GCS_META_MATDESC: &str = "x-goog-meta-matdesc";
/// XML-API create-only precondition: generation 0 means "no live generation",
/// so the write succeeds only if the object does not already exist.
const GCS_IF_GENERATION_MATCH: &str = "x-goog-if-generation-match";

#[derive(Clone, Copy)]
enum GcsUploadHeader {
    GenerationMatch,
    Digest,
    EncryptionData,
    MaterialDescription,
}

impl GcsUploadHeader {
    fn name(self) -> &'static str {
        match self {
            Self::GenerationMatch => GCS_IF_GENERATION_MATCH,
            Self::Digest => GCS_META_SFC_DIGEST,
            Self::EncryptionData => GCS_META_ENCRYPTIONDATA,
            Self::MaterialDescription => GCS_META_MATDESC,
        }
    }
}

#[derive(Clone, Copy)]
struct GcsCseUploadMetadata<'a> {
    encryption_data: &'a str,
    material_description: &'a str,
}

#[derive(Clone, Copy)]
struct GcsUploadHeaders<'a> {
    conditional_create: bool,
    digest: &'a str,
    cse: Option<GcsCseUploadMetadata<'a>>,
}

impl<'a> GcsUploadHeaders<'a> {
    fn emitted(self) -> impl Iterator<Item = (&'static str, &'a str)> {
        let generation = self
            .conditional_create
            .then_some((GcsUploadHeader::GenerationMatch.name(), "0"));
        let digest = std::iter::once((GcsUploadHeader::Digest.name(), self.digest));
        let cse = self.cse.into_iter().flat_map(|cse| {
            [
                (GcsUploadHeader::EncryptionData.name(), cse.encryption_data),
                (
                    GcsUploadHeader::MaterialDescription.name(),
                    cse.material_description,
                ),
            ]
        });

        generation.into_iter().chain(digest).chain(cse)
    }

    fn apply_to(self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in self.emitted() {
            request = request.header(name, value);
        }
        request
    }
}

/// Uploads a file to GCS, skipping when either:
///   * the object already exists and `overwrite` is false (existence skip), or
///   * the caller opted in via `skip_upload_on_content_match` and the remote
///     object's stored SHA-256 (`x-goog-meta-sfc-digest`) matches the local
///     payload's SHA-256 under `OVERWRITE=TRUE` (content-match skip).
///
/// The decision is shared with S3 and Azure via `super::skip_upload_decision`;
/// gating the content-match skip on the flag restores legacy-Python parity
/// (GCS previously skipped matching content unconditionally).
///
/// The HEAD probe is elided entirely when neither skip could fire
/// (`head_needed = !overwrite || skip_upload_on_content_match`) — matching
/// the "no HEAD issued when overwrite=true and skip=false" behavior of the
/// other clouds.
///
/// `refresher` drives the reactive stage-info recovery introduced by gaps
/// 2.1 (URL expiry) and 2.4 (token expiry):
/// - On HTTP 401 (bearer expired): the `GcsTokenRefresher` adapter calls
///   `refresher.refresh()` (coalesced, 10-min window) and retries with the
///   rotated creds. A second consecutive 401 with the same bearer surfaces
///   the existing `GcsUploadError::TokenExpired` — matching libsfclient's
///   `m_lastRefreshTokenSec` gate (`FileTransferAgent.cpp:412`).
/// - On HTTP 400 in presigned mode: an outer loop calls
///   `refresher.refresh_url()` (no coalesce) and retries with the rotated
///   `presignedUrl` from the cache. A second consecutive 400 surfaces the
///   new `GcsUploadError::PresignedUrlExpired` — matching Python's two-strike
///   guard in `gcs_storage_client.py`.
///
/// When `refresher` is `None`, neither recovery fires and the old shape is
/// preserved (400 stays on the wire-level retry list via `gcs_retry_policy`;
/// 401 surfaces as `TokenExpired` exactly as before).
///
/// Pub so `file_manager::internal` can re-export this to integration tests.
// One arg over the 7-arg clippy threshold (multipart + the opt-in
// `skip_upload_on_content_match`); mirrors Azure's `upload_to_azure_or_skip`.
#[cfg(any(test, feature = "test-utils"))]
#[allow(clippy::too_many_arguments)]
pub async fn upload_to_gcs_or_skip(
    prepared: PreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<UploadStatus, GcsUploadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectPut)
        .await?;
    upload_to_gcs_or_skip_admitted(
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
        &permit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_to_gcs_or_skip_admitted(
    prepared: PreparedUpload,
    stage_info: &StageInfo,
    filename: &str,
    overwrite: bool,
    skip_upload_on_content_match: bool,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    tx: TransferCtx<'_>,
    _transfer: &TransferOp,
    deadline: Deadline,
    file_permit: &RequestPermit,
) -> Result<UploadStatus, GcsUploadError> {
    let _ = multipart;
    let client = create_gcs_client(
        stage_info,
        tx.http_client
            .and_then(cloud_http::StorageHttpClient::reqwest),
    )
    .await?;
    let key = format!("{}{filename}", stage_info.key_prefix);
    let using_presigned_url = stage_info.presigned_url.is_some();
    let refresher = tx.refresher;
    let has_refresher = refresher.is_some();

    // With a refresher, 400 is removed from the wire-level retry list — we
    // handle it reactively here by rotating the URL. Without a refresher,
    // the injected policy keeps the legacy 400-retry-with-same-URL fallback.
    let mut wire_policy = if has_refresher {
        without_400(policy)
    } else {
        policy.clone()
    };
    // A 412 means an unchanged request's precondition is false. Retrying is
    // never useful, including for an unexpected 412 on an unconditional PUT.
    wire_policy.extra_retryable_statuses.remove(&412);

    // Two-strike URL-refresh model. `make_attempt` is a factory that captures
    // `base` (the stage-info for this strike) so the attempt body is written
    // once and called twice with different bases.
    let make_attempt = |base: &StageInfo| {
        let base = base.clone();
        let prepared = prepared.clone();
        let key = key.clone();
        let client = client.clone();
        let wire_policy = wire_policy.clone();
        move |snapshot: super::types::StageInfoSnapshot| {
            let stage_info = base.with_snapshot(snapshot);
            let prepared = prepared.clone();
            let key = key.clone();
            let client = client.clone();
            let wire_policy = wire_policy.clone();
            async move {
                let (url, token) = resolve_url_and_token(&stage_info, &key, None)
                    .map_err(map_gcs_request_error_for_attempt)?;
                let conditional_create = !overwrite;

                // Elide the HEAD when neither skip branch could fire (mirrors
                // Azure/S3): with overwrite=true and the flag off there is
                // nothing to check, so we go straight to the PUT.
                let head_needed = !overwrite || skip_upload_on_content_match;
                let head = if head_needed {
                    check_file_exists_gcs(&client, &url, token, &wire_policy, deadline, file_permit)
                        .await
                        .map_err(map_gcs_request_error_for_attempt)?
                } else {
                    GcsHeadResult::NotFound
                };

                // `prepared.digest` is the SHA-256 of the (compressed) plaintext for both
                // SSE and CSE stages (see `encryption.rs`), so it is stable across uploads
                // of identical content and matches the digest stored by this and other
                // drivers, regardless of the encryption mode.
                let remote_head = match &head {
                    GcsHeadResult::Found { digest } => super::RemoteHead::Present {
                        digest: digest.as_deref(),
                    },
                    GcsHeadResult::NotFound => super::RemoteHead::Absent,
                };
                if let Some(status) = super::skip_upload_decision(
                    LocationType::Gcs,
                    overwrite,
                    skip_upload_on_content_match,
                    &remote_head,
                    &prepared.digest,
                    &key,
                ) {
                    return Ok(status);
                }

                let upload = upload_to_gcs(
                    &client,
                    &url,
                    token,
                    prepared,
                    &wire_policy,
                    conditional_create,
                    deadline,
                    file_permit,
                )
                .await
                .map_err(map_gcs_request_error_for_attempt);

                match upload {
                    Ok(()) => Ok(UploadStatus::Uploaded),
                    Err(GcsAttemptError::Other(GcsUploadError::GcsHttp {
                        status_code: 412,
                        ..
                    })) if conditional_create => {
                        tracing::info!(
                            "GCS conditional upload for {key} returned 412 Precondition Failed; \
                             treating as Skipped"
                        );
                        Ok(UploadStatus::Skipped)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    };

    let first = run_gcs_with_token_refresh(
        refresher,
        stage_info,
        |e| gcs_upload_error::StageInfoRefreshSnafu.into_error(e),
        make_attempt(stage_info),
    )
    .await;

    let needs_url_refresh = matches!(
        first,
        Err(GcsUploadError::GcsHttp {
            status_code: 400,
            ..
        })
    ) && using_presigned_url
        && has_refresher;

    if !needs_url_refresh {
        return first;
    }

    tracing::debug!("GCS PUT returned 400 in presigned mode; refreshing per-file URL and retrying");
    let refreshed_stage_info = {
        let Some(r) = refresher else {
            // Invariant: needs_url_refresh is only true when has_refresher
            // is true, so refresher must be Some here.
            unreachable!("refresher is Some: needs_url_refresh requires has_refresher");
        };
        match r.refresh_url(Some(filename)).await {
            Ok(_) => {}
            Err(StageInfoRefreshError::PresignedUrlRefreshSkipped { .. }) => {
                // The PUT command had no parseable file:// path to rewrite for
                // this file, so a per-file URL refresh wasn't possible. Fail
                // fast rather than risk misrouting to another file's URL.
                tracing::warn!(
                    "GCS PUT 400 in presigned mode; per-file URL refresh not possible — \
                     surfacing PresignedUrlExpired"
                );
                return gcs_upload_error::PresignedUrlExpiredSnafu.fail();
            }
            Err(e) => return Err(gcs_upload_error::StageInfoRefreshSnafu.into_error(e)),
        }
        stage_info.with_snapshot(r.cache().snapshot())
    };

    let second = run_gcs_with_token_refresh(
        refresher,
        &refreshed_stage_info,
        |e| gcs_upload_error::StageInfoRefreshSnafu.into_error(e),
        make_attempt(&refreshed_stage_info),
    )
    .await;

    match second {
        Err(GcsUploadError::GcsHttp {
            status_code: 400, ..
        }) => {
            tracing::warn!(
                "GCS PUT returned 400 again after URL refresh; failing fast with PresignedUrlExpired"
            );
            gcs_upload_error::PresignedUrlExpiredSnafu.fail()
        }
        other => other,
    }
}

/// Downloads a file from GCS and returns data with optional encryption metadata.
/// For SSE stages the metadata headers will be absent and `None` is returned.
///
/// The body length is verified against the GCS `Content-Length` header when
/// both are unambiguous (no `Content-Encoding` rewrite by the HTTP layer,
/// no chunked transfer). When the header is absent or `Content-Encoding` is
/// present the check is skipped.
///
/// `cloud_byte_count` reflects the on-cloud (pre-decryption) byte count of
/// the object — taken from the collected body length, which equals the
/// GCS `Content-Length` for non-streamed responses. This is the wire byte
/// count, not the decrypted/decoded size of the original file.
///
/// If this function ever switches to a streaming body reader, the
/// Content-Length check must move into the byte-counting stream wrapper.
///
/// `per_file_presigned_url` is the URL GS issued for this specific file via
/// `data.presignedUrls[i]` on GCS GET in presigned-only mode. When `Some`,
/// it takes precedence over `stage_info.presigned_url` (Strategy 0 in
/// `resolve_url_and_token`); when `None`, the function falls back to the
/// existing strategies (PUT-side single presigned URL, then bearer token,
/// then `MissingGcsCredentials`).
///
/// `per_file_index` is the file's position in the GET batch — used after a
/// 400-triggered URL refresh to re-pick `presigned_urls[per_file_index]`
/// from the refresher cache (the refreshed snapshot carries a fresh
/// `presignedUrls[]` array from GS).
///
/// `refresher` enables reactive stage-info recovery — see
/// `upload_to_gcs_or_skip` for the 401/400 handling shape. Specifically for
/// GET:
/// - 401 → `refresher.refresh()` (coalesced) → retry with rotated bearer.
/// - 400 in presigned mode → `refresher.refresh_url()` (no coalesce) →
///   re-pick `presigned_urls[per_file_index]` from the new snapshot, retry.
///
/// Returns the successful response (headers available, body not yet consumed);
/// shared by `download_from_gcs` (buffered) and `download_from_gcs_streaming`
/// so both download paths get this 401/400 refresh handling.
#[allow(clippy::too_many_arguments)]
async fn gcs_get_with_refresh(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    tx: TransferCtx<'_>,
    deadline: Deadline,
    file_permit: &RequestPermit,
) -> Result<reqwest::Response, GcsDownloadError> {
    let client = create_gcs_client(
        stage_info,
        tx.http_client
            .and_then(cloud_http::StorageHttpClient::reqwest),
    )
    .await?;
    let key = format!("{}{filename}", stage_info.key_prefix);
    // Either presigned-URL source enables the 400-handling: the URL may
    // have expired and reissuing it produces a fresh signature. The
    // PUT-side single-slot URL and the per-file GET list are both signed
    // and both subject to the same expiry semantics.
    let using_presigned_url =
        per_file_presigned_url.is_some() || stage_info.presigned_url.is_some();
    let has_refresher = tx.refresher.is_some();
    // With a refresher, 400 is removed from the wire-level retry list — we
    // handle it reactively here. Without a refresher, the injected policy
    // keeps the legacy 400-retry-with-same-URL fallback so today's tests pass.
    let wire_policy = if has_refresher {
        without_400(policy)
    } else {
        policy.clone()
    };
    let initial_per_file_url = per_file_presigned_url.map(str::to_string);

    // Two-strike URL-refresh model. `make_attempt` is a factory that takes
    // `base` (the stage-info for this strike) and `per_file_url`, returning
    // the attempt closure for `run_gcs_with_token_refresh`. Writing the body
    // once eliminates the duplication between first and second strikes.
    // Per-file URL re-pick after a 400 stays outside the closure.
    // `Option<&mut dyn Trait>` reborrows prevent extracting the two-strike
    // orchestration itself into a shared async helper across sequential awaits.
    let make_attempt = |base: &StageInfo, per_file_url: Option<String>| {
        let base = base.clone();
        let key = key.clone();
        let client = client.clone();
        let wire_policy = wire_policy.clone();
        move |snapshot: super::types::StageInfoSnapshot| {
            let stage_info = base.with_snapshot(snapshot);
            let key = key.clone();
            let client = client.clone();
            let per_file_url = per_file_url.clone();
            let wire_policy = wire_policy.clone();
            async move {
                let (url, token) =
                    resolve_url_and_token(&stage_info, &key, per_file_url.as_deref())
                        .map_err(map_gcs_request_error_for_attempt)?;

                let response = cloud_http::run_within_deadline(
                    &wire_policy,
                    deadline,
                    file_permit,
                    |elapsed, budget| GcsRequestError::DeadlineExceeded { elapsed, budget },
                    |remaining_policy| async move {
                        gcs_request_with_retry(
                            || {
                                let mut req = client.get(&url);
                                if let Some(ref t) = token {
                                    req = req.bearer_auth(t);
                                }
                                req
                            },
                            Method::GET,
                            &remaining_policy,
                        )
                        .await
                    },
                )
                .await
                .map_err(map_gcs_request_error_for_attempt)?;
                Ok(response)
            }
        }
    };

    let first = run_gcs_with_token_refresh(
        tx.refresher,
        stage_info,
        |e| gcs_download_error::StageInfoRefreshSnafu.into_error(e),
        make_attempt(stage_info, initial_per_file_url.clone()),
    )
    .await;

    let needs_url_refresh = matches!(
        first,
        Err(GcsDownloadError::GcsHttp {
            status_code: 400,
            ..
        })
    ) && using_presigned_url
        && has_refresher;

    let response = if !needs_url_refresh {
        first?
    } else {
        // GET-side presigned URL refresh is a deliberate enhancement beyond
        // legacy drivers: Python's `_update_presigned_url` returns early for
        // non-PUT statements, so a GET 400 would simply exhaust retries on the
        // same URL and fail. The two-strike guard here is more conservative —
        // fail rather than misroute — and aligns with the legacy "fail fast"
        // stance.
        tracing::debug!(
            "GCS GET returned 400 in presigned mode; refreshing per-file URL and retrying"
        );
        let (refreshed_stage_info, refreshed_per_file_url) = {
            let Some(r) = tx.refresher else {
                // Invariant: needs_url_refresh is only true when has_refresher
                // is true, so refresher must be Some here.
                unreachable!("refresher is Some: needs_url_refresh requires has_refresher");
            };
            r.refresh_url(None)
                .await
                .context(gcs_download_error::StageInfoRefreshSnafu)?;
            let snap = r.cache().snapshot();
            let new_url = snap
                .presigned_urls
                .as_ref()
                .and_then(|urls| urls.get(per_file_index))
                .cloned()
                .flatten();
            // If the original request used a per-file presigned URL and the
            // refreshed snapshot does not supply one for this index, refuse the
            // fall-through to the single-slot presigned_url (PUT-side) or
            // bearer token — routing to either would serve the wrong object.
            if initial_per_file_url.is_some() && new_url.is_none() {
                return gcs_download_error::PresignedUrlExpiredSnafu.fail();
            }
            let new_stage_info = stage_info.with_snapshot(snap);
            (new_stage_info, new_url)
        };

        let second = run_gcs_with_token_refresh(
            tx.refresher,
            &refreshed_stage_info,
            |e| gcs_download_error::StageInfoRefreshSnafu.into_error(e),
            make_attempt(&refreshed_stage_info, refreshed_per_file_url),
        )
        .await;

        match second {
            Ok(response) => response,
            Err(GcsDownloadError::GcsHttp {
                status_code: 400, ..
            }) => {
                tracing::warn!(
                    "GCS GET returned 400 again after URL refresh; failing fast with PresignedUrlExpired"
                );
                return gcs_download_error::PresignedUrlExpiredSnafu.fail();
            }
            Err(e) => return Err(e),
        }
    };

    Ok(response)
}

/// Downloads a file from GCS into a buffered `DownloadResponse` (full body held
/// in memory). Used by the buffered consumers and the integration/retry tests;
/// `download_from_gcs_streaming` is the no-buffering variant. Both share
/// `gcs_get_with_refresh` for token/URL-refresh-aware response acquisition.
pub async fn download_from_gcs(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    refresher: Option<&dyn StageInfoRefresher>,
    transfer: &TransferOp,
) -> Result<DownloadResponse, GcsDownloadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    let response = gcs_get_with_refresh(
        stage_info,
        filename,
        per_file_presigned_url,
        policy,
        per_file_index,
        TransferCtx::new(refresher, None),
        deadline,
        &permit,
    )
    .await?;

    let headers = response.headers();
    let digest = try_get_header(headers, GCS_META_SFC_DIGEST)?;

    let expected_length: Option<u64> = match headers.get(reqwest::header::CONTENT_LENGTH) {
        Some(val) => match val.to_str().ok().and_then(|s| s.parse::<u64>().ok()) {
            Some(len) => Some(len),
            None => {
                tracing::warn!(
                    "Malformed Content-Length header on GCS download response, skipping length check"
                );
                None
            }
        },
        None => None,
    };
    let has_content_encoding = headers.get(reqwest::header::CONTENT_ENCODING).is_some();

    let file_metadata = match try_get_header(headers, GCS_META_ENCRYPTIONDATA)? {
        Some(encryption_data_str) => {
            let enc_data: EncryptionData = serde_json::from_str(&encryption_data_str)
                .context(gcs_download_error::DeserializationSnafu)?;

            let mat_desc_str = try_get_header(headers, GCS_META_MATDESC)?.context(
                gcs_download_error::MissingMetadataSnafu {
                    field: GCS_META_MATDESC,
                },
            )?;
            let material_desc: MaterialDescription = serde_json::from_str(&mat_desc_str)
                .context(gcs_download_error::DeserializationSnafu)?;

            Some(EncryptedFileMetadata {
                encrypted_key: enc_data.wrapped_content_key.encrypted_key,
                iv: enc_data.content_encryption_iv,
                material_desc,
            })
        }
        None => None,
    };

    let data = response
        .bytes()
        .await
        .map_err(|source| GcsRequestError::Http { source })?
        .to_vec();
    drop(permit);
    let actual_len = data.len() as u64;

    if let Some(expected) = expected_length {
        if has_content_encoding {
            tracing::debug!(
                "Content-Encoding present on GCS response, skipping Content-Length verification"
            );
        } else if expected != actual_len {
            return gcs_download_error::ContentLengthMismatchSnafu {
                expected,
                actual: actual_len,
            }
            .fail();
        }
    } else {
        tracing::debug!("No Content-Length header on GCS response, skipping length verification");
    }

    let cloud_byte_count = actual_len as i64;

    Ok(DownloadResponse {
        data,
        digest,
        file_metadata,
        cloud_byte_count,
    })
}

/// Outcome of the pre-upload HEAD request against a GCS object.
///
/// `Found { digest }` carries the `x-goog-meta-sfc-digest` user-metadata
/// value (a Base64 SHA-256 string) when present. `digest` is `None` when
/// the header is absent (older objects, libsfclient S3-style uploads, etc.)
/// or when its bytes are not valid UTF-8. Callers must never log the digest
/// value — it is treated as PII-adjacent, matching the redaction discipline
/// elsewhere in this file.
#[derive(Debug, PartialEq, Eq)]
enum GcsHeadResult {
    NotFound,
    Found { digest: Option<String> },
}

/// Issue a HEAD against the GCS object and return `Found { digest }` on
/// 200, or `NotFound` otherwise.
///
/// Any non-200 status (including 403 / unexpected codes) and any
/// transport-level error are treated as `NotFound` — the caller falls
/// through to a PUT. A malformed sfc-digest header yields
/// `Found { digest: None }`; the digest comparison then misses and the
/// upload proceeds.
///
/// Cloud status and transport failures remain fail-open, but admission failure
/// is typed and propagated so cancellation/deadline can never fall through to
/// a PUT.
async fn check_file_exists_gcs(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<GcsHeadResult, GcsRequestError> {
    let response = cloud_http::run_within_deadline(
        policy,
        deadline,
        permit,
        |elapsed, budget| GcsRequestError::DeadlineExceeded { elapsed, budget },
        |remaining_policy| async move {
            let mut request = client.head(url);
            if let Some(t) = token {
                request = request.bearer_auth(t);
            }
            match remaining_policy.max_elapsed {
                Some(budget) => tokio::time::timeout(budget, request.send())
                    .await
                    .map_err(|_| GcsRequestError::DeadlineExceeded {
                        elapsed: budget,
                        budget,
                    }),
                None => Ok(request.send().await),
            }
        },
    )
    .await?;

    Ok(match response {
        Ok(resp) => match resp.status() {
            StatusCode::OK => {
                let digest = match try_get_header(resp.headers(), GCS_META_SFC_DIGEST) {
                    Ok(value) => value,
                    Err(_) => {
                        tracing::warn!(
                            "Non-UTF8 {GCS_META_SFC_DIGEST} header on GCS HEAD response, \
                             ignoring digest"
                        );
                        None
                    }
                };
                GcsHeadResult::Found { digest }
            }
            StatusCode::NOT_FOUND => GcsHeadResult::NotFound,
            StatusCode::FORBIDDEN => {
                tracing::warn!(
                    "Access denied checking file existence in GCS, proceeding with upload"
                );
                GcsHeadResult::NotFound
            }
            status => {
                tracing::warn!(
                    "Unexpected status {status} checking GCS file existence, proceeding with upload"
                );
                GcsHeadResult::NotFound
            }
        },
        Err(e) => {
            log_foreign_error!(
                warn,
                e,
                "Error checking GCS file existence, proceeding with upload"
            );
            GcsHeadResult::NotFound
        }
    })
}

/// Upload data to GCS with retry logic.
///
/// Every file goes out as one non-resumable PUT, at any size. There is no
/// chunked or resumable path above the multipart threshold, because on GCS a
/// resumable upload in chunks measured about three times slower than a single
/// PUT. GCS is therefore the one cloud whose uploads are not split into parts.
///
/// Streams the body without buffering the whole file in memory:
/// - `ByteSource::Path` opens the file on each retry attempt via
///   `tokio::fs::File` and wraps it in a streaming `reqwest::Body` — the
///   file content is never fully resident in memory at the same time.
/// - `ByteSource::Bytes` (the usual case after client-side encryption) uses
///   the already-in-memory ciphertext directly. It is an `Arc`-backed
///   `bytes::Bytes`, so the per-retry clone in `body_for` is an O(1)
///   reference-count bump — no copy of the ciphertext.
///
/// Sets encryption metadata headers only when client-side encryption was used.
///
/// Returns the internal `GcsRequestError` so the attempt-error mapper can
/// dispatch `TokenExpired` into `GcsAttemptError::TokenExpired` (handled by
/// `run_gcs_with_token_refresh`) versus everything else into `Other`.
#[allow(clippy::too_many_arguments)]
async fn upload_to_gcs(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    prepared: PreparedUpload,
    policy: &RetryPolicy,
    conditional_create: bool,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<(), GcsRequestError> {
    // `body_for` re-opens the source per retry (a `Path` re-open or an O(1)
    // `Bytes` refcount clone). `prepared` is held until this fn returns, so a
    // gzip-tempfile guard inside `prepared.source` outlives the upload + every
    // retry. The CSE params (cloud metadata + encryptor) are both present or
    // both absent — unbundle them once.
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
        .context(SerializationSnafu)?;

    let mat_desc_str = encryption_metadata
        .as_ref()
        .map(|enc_meta| serde_json::to_string(&enc_meta.material_desc))
        .transpose()
        .context(SerializationSnafu)?;

    let cse_headers = encryption_data_str
        .as_deref()
        .zip(mat_desc_str.as_deref())
        .map(
            |(encryption_data, material_description)| GcsCseUploadMetadata {
                encryption_data,
                material_description,
            },
        );
    let upload_headers = GcsUploadHeaders {
        conditional_create,
        digest: &digest,
        cse: cse_headers,
    };
    if conditional_create
        && token.is_none()
        && !presigned_url_signs_required_upload_headers(url, upload_headers)
    {
        return Err(GcsRequestError::ConditionalCreateUnsupported);
    }

    // Set Content-Length explicitly on every GCS upload, mirroring Azure: a
    // streaming `reqwest::Body` (a wrapped CSE stream, or a `tokio::fs::File`
    // for an SSE `Path` source) has no length reqwest can infer, so without this
    // it falls back to `Transfer-Encoding: chunked`. CSE uses the analytic
    // ciphertext length; SSE uses the source length (file metadata / buffer len).
    let content_length = match &encryptor {
        Some(enc) => enc.cipher_len(),
        None => match &source {
            ByteSource::Bytes(b) => b.len() as i64,
            ByteSource::Path(p) => {
                tokio::fs::metadata(p).await.context(SourceIoSnafu)?.len() as i64
            }
        },
    };

    multipart::compute_part_size(content_length as u64, &MultipartConfig::GCS).map_err(|e| {
        GcsRequestError::FileTooLarge {
            detail: e.to_string(),
        }
    })?;

    // Own everything the per-attempt async closure touches so the closure is
    // self-contained (`'static`): an `AsyncFn` whose returned future borrowed
    // these from this frame couldn't satisfy the `'static` bound the FFI/trait
    // futures require. `reqwest::Client` clone is a cheap `Arc` bump.
    let client = client.clone();
    let url_owned = url.to_string();
    let token = token.map(str::to_string);
    gcs_upload_with_retry(
        async move || {
            // CSE → lazy AES-CBC encrypting stream; SSE Path → fresh
            // tokio::fs::File per retry; SSE Bytes → O(1) Arc clone.
            let body = cloud_http::body_for(&source, encryptor.as_ref())
                .await
                .context(SourceIoSnafu)?;

            // TODO(SNOW-3701467): add an in-transit integrity checksum (GCS verifies
            // `x-goog-hash: crc32c=<base64>` on upload, 400 on mismatch) to match the
            // S3 PUT path. Today this relies only on TLS + the GET-time `sfc-digest`
            // (verified over plaintext, on read), so corruption isn't caught at PUT.
            let cse = encryption_data_str
                .as_deref()
                .zip(mat_desc_str.as_deref())
                .map(
                    |(encryption_data, material_description)| GcsCseUploadMetadata {
                        encryption_data,
                        material_description,
                    },
                );
            let mut req = GcsUploadHeaders {
                conditional_create,
                digest: &digest,
                cse,
            }
            .apply_to(
                client
                    .put(&url_owned)
                    .header(reqwest::header::CONTENT_LENGTH, content_length)
                    .body(body),
            );
            if let Some(t) = &token {
                req = req.bearer_auth(t);
            }
            Ok(req)
        },
        &Method::PUT,
        url,
        policy,
        deadline,
        permit,
    )
    .await?;

    tracing::debug!("GCS upload successful");
    Ok(())
}

// --- Retry logic (delegates to http::retry) ---

/// Returns a retry policy tuned for GCS file-transfer operations.
///
/// GCS treats 403 as retryable (temporary credential issues), and 400 is
/// retryable when using presigned URLs (URL may have expired).
///
/// Single source of truth for the production policy: built at the GCS entry
/// fns (where `using_presigned_url` is known) and passed by `&RetryPolicy`
/// into the transfer fns, so the wire-retry helpers share one policy and
/// tests can inject a zero-backoff variant (`internal::gcs_test_retry_policy`).
///
/// When a refresher is wired in, 400 is removed from the wire-level retry
/// list at the entry fn (see `strip_400`) because the reactive recovery in
/// `upload_to_gcs_or_skip` / `download_from_gcs` handles it by rotating the
/// presigned URL — blind retry against the same dead URL would just burn the
/// retry budget. The legacy no-refresher path keeps 400 retryable to preserve
/// today's behavior for callers that don't pass a refresher.
pub(crate) fn gcs_retry_policy(using_presigned_url: bool, base: &RetryPolicy) -> RetryPolicy {
    let mut policy = base.clone();
    policy.extra_retryable_statuses.insert(403);
    if using_presigned_url {
        policy.extra_retryable_statuses.insert(400);
    }
    policy
}

/// Returns a clone of `policy` with HTTP 400 removed from the retryable set.
///
/// Used by the entry fns when a refresher is present: the reactive URL-refresh
/// recovery owns the 400 case, so blind wire-level retry against the dead URL
/// must not also fire.
fn without_400(policy: &RetryPolicy) -> RetryPolicy {
    let mut p = policy.clone();
    p.extra_retryable_statuses.remove(&400);
    p
}

/// Executes a GCS HTTP request with retry, then checks for GCS-specific status codes.
///
/// Takes the injected `&RetryPolicy` (not a bare `max_attempts`) so the
/// *backoff* is injectable — production passes `gcs_retry_policy(..)` while
/// tests pass a zero-backoff variant (`internal::gcs_test_retry_policy`).
///
/// Transfer leaves wrap this helper in the scoped or deferred-body admission
/// seam. This helper itself remains admission-agnostic so the shared
/// GS-capable retry loop is never globally gated.
async fn gcs_request_with_retry<F>(
    build_request: F,
    method: Method,
    policy: &RetryPolicy,
) -> Result<reqwest::Response, GcsRequestError>
where
    F: Fn() -> reqwest::RequestBuilder,
{
    let http_ctx = HttpContext::new(method, "gcs-transfer");

    let response =
        http_execute_with_retry(build_request, &http_ctx, policy, |r| async move { Ok(r) })
            .await
            .map_err(map_http_error)?;

    if response.status().is_success() {
        return Ok(response);
    }

    // 401: token expired — propagate up so the query layer can re-execute
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(GcsRequestError::TokenExpired);
    }

    let status_code = response.status().as_u16();
    let body = cloud_http::read_error_body(response).await;
    Err(GcsRequestError::GcsHttp { status_code, body })
}

/// Adapter that wires `GcsRequestError` variants into the shared
/// [`cloud_http::upload_with_retry`] loop. The 401 special-case is GCS-only
/// — Snowflake's GS layer drives token refresh from a `TokenExpired` error,
/// so the upload path must propagate it eagerly (as `GcsRequestError::TokenExpired`)
/// rather than retrying, letting `upload_to_gcs_or_skip` orchestrate the refresh.
struct GcsUploadRetry;

impl UploadRetryAdapter for GcsUploadRetry {
    type Err = GcsRequestError;
    type BuildErr = GcsRequestError;

    fn on_build_err(&self, e: GcsRequestError) -> GcsRequestError {
        e
    }

    fn on_special_status(&self, status: StatusCode) -> Option<GcsRequestError> {
        (status == StatusCode::UNAUTHORIZED).then_some(GcsRequestError::TokenExpired)
    }

    fn on_http_failure(&self, status_code: u16, body: String) -> GcsRequestError {
        GcsRequestError::GcsHttp { status_code, body }
    }

    fn on_transport(&self, e: reqwest::Error) -> GcsRequestError {
        GcsRequestError::Http { source: e }
    }

    fn on_exhausted(&self, detail: String) -> GcsRequestError {
        GcsRequestError::RetryExhausted {
            detail: format!("GCS upload {detail}"),
        }
    }

    fn on_deadline_exceeded(
        &self,
        elapsed: std::time::Duration,
        budget: std::time::Duration,
    ) -> GcsRequestError {
        GcsRequestError::DeadlineExceeded { elapsed, budget }
    }
}

/// Executes a GCS upload with retry, accepting a **fallible** request-builder closure.
///
/// Unlike `gcs_request_with_retry`, the closure may return `Err(GcsRequestError)`
/// (e.g. if the source file cannot be opened on a retry attempt). A build failure
/// is treated as non-retryable and propagated immediately — it indicates a local
/// problem (missing file, permission denied) rather than a transient network error.
///
/// Returns `GcsRequestError` so the caller (`upload_to_gcs`) keeps the same
/// token-refresh dispatch (`map_gcs_request_error_for_attempt`) as the
/// non-streaming path.
///
/// Takes the injected `&RetryPolicy` (not a bare `max_attempts`) for the same
/// reason as `gcs_request_with_retry`: the backoff is injectable for tests.
///
/// See `docs/design/transfer-governor.md`.
async fn gcs_upload_with_retry<F>(
    build_request: F,
    method: &Method,
    url: &str,
    policy: &RetryPolicy,
    deadline: Deadline,
    permit: &RequestPermit,
) -> Result<(), GcsRequestError>
where
    F: AsyncFn() -> Result<reqwest::RequestBuilder, GcsRequestError>,
{
    cloud_http::upload_with_retry(
        policy,
        &GcsUploadRetry,
        method,
        url,
        build_request,
        deadline,
        permit,
    )
    .await
}

fn map_http_error(e: HttpError) -> GcsRequestError {
    match e {
        HttpError::Transport { source, .. } => GcsRequestError::Http { source },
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
        } => GcsRequestError::DeadlineExceeded {
            elapsed,
            budget: configured,
        },
        other @ HttpError::MaxAttempts { .. }
        | other @ HttpError::RetryAfterExceeded { .. }
        | other @ HttpError::ResponseTooLarge { .. }
        | other @ HttpError::BodyReadTimeout { .. }
        | other @ HttpError::ResponseTimeout { .. } => GcsRequestError::RetryExhausted {
            detail: other.to_string(),
        },
    }
}

// --- Helpers ---

// Shared by both the upload (`upload_to_gcs_or_skip`) and download
// (`gcs_get_with_refresh`) call sites — if client construction is ever split
// per direction (as `create_s3_client`'s `provider_name` param anticipates),
// add the equivalent GCS case here too.
async fn create_gcs_client(
    stage_info: &StageInfo,
    shared: Option<&reqwest::Client>,
) -> Result<reqwest::Client, GcsRequestError> {
    match shared {
        Some(client) => Ok(client.clone()),
        None => cloud_http::build_azure_gcs_client(&stage_info.transport)
            .await
            .map_err(|e| {
                ClientSetupSnafu {
                    detail: e.to_string(),
                }
                .build()
            }),
    }
}

/// Constructs the GCS URL and extracts the bearer token from stage info.
///
/// URL strategy priority (matching JDBC/ODBC/Python):
/// 0. Per-file presigned URL (GET, `data.presignedUrls[i]`) — use directly,
///    no token. Wins over the stage-info single slot to mirror Python's
///    `meta.presigned_url or stage_info.get("presignedUrl")` order in
///    `gcs_storage_client.py:77`. Reasoning: GS issues this URL for this
///    specific object; the token is generic and may have narrower ACLs.
/// 1. `stage_info.presigned_url` (PUT-side single slot) — use directly,
///    no token. PUT path is unchanged by step 2.2.
/// 2. Server endpoint — `https://{bucket}.{endpoint}/{key}` when
///    `useVirtualUrl`, else `https://{endpoint}/{bucket}/{key}`
/// 3. Virtual host — `https://{bucket}.storage.googleapis.com/{key}`
/// 4. Regional — `https://storage.{region}.rep.googleapis.com/{bucket}/{key}`
/// 5. Default — `https://storage.googleapis.com/{bucket}/{key}`
fn resolve_url_and_token<'a>(
    stage_info: &'a StageInfo,
    key: &str,
    per_file_presigned_url: Option<&str>,
) -> Result<(String, Option<&'a str>), GcsRequestError> {
    // Strategy 0: per-file presigned URL (GCS GET multi-file path)
    if let Some(presigned) = per_file_presigned_url {
        return Ok((presigned.to_string(), None));
    }

    // Strategy 1: stage-info presigned URL (PUT path)
    if let Some(presigned) = &stage_info.presigned_url {
        return Ok((presigned.clone(), None));
    }

    let token = gcs_token_from_creds(&stage_info.creds)?;
    let url = build_gcs_url(stage_info, key);
    Ok((url, Some(token)))
}

fn gcs_token_from_creds(creds: &CloudCredentials) -> Result<&str, GcsRequestError> {
    match creds {
        CloudCredentials::Gcs {
            gcs_access_token: Some(token),
        } => Ok(token.reveal().as_str()),
        _ => Err(GcsRequestError::MissingGcsCredentials),
    }
}

/// Whether a GCS V4 signed URL authorizes every `x-goog-*` header emitted by
/// a conditional upload.
///
/// A DRV-22 live probe against an internal temporary stage in GCP us-central1
/// received a V4 URL with only `host` in `X-Goog-SignedHeaders`. On that URL,
/// adding either `x-goog-meta-sfc-digest` or `x-goog-if-generation-match`
/// returned `400 MalformedSecurityHeader`; a bare PUT and a non-`x-goog`
/// unsigned header succeeded. The probe used an `OVERWRITE=TRUE` command and
/// did not cover external stages, other regions, or overwrite-specific GS URL
/// generation, so this function checks each actual URL instead of assuming all
/// GS URLs have the observed shape. A V2 URL has no signed-header list and
/// therefore also fails this check.
fn presigned_url_signs_required_upload_headers(url: &str, headers: GcsUploadHeaders<'_>) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        parsed
            .query_pairs()
            .find(|(name, _)| name.eq_ignore_ascii_case("X-Goog-SignedHeaders"))
            .is_some_and(|(_, value)| {
                let signs = |required: &str| {
                    value
                        .split(';')
                        .any(|header| header.eq_ignore_ascii_case(required))
                };
                headers.emitted().all(|(required, _value)| signs(required))
            })
    })
}

/// Builds the GCS URL based on endpoint/virtual/regional flags.
fn build_gcs_url(stage_info: &StageInfo, key: &str) -> String {
    let encoded_key = percent_encode_path(key);

    // Strategy 2: custom endpoint
    if let Some(ep) = stage_info.endpoint.as_deref().map(str::trim)
        && !ep.is_empty()
    {
        let (scheme, host) = ep.split_once("://").unwrap_or(("https", ep));
        let host = host.trim_end_matches('/');
        return if stage_info.use_virtual_url {
            format!("{scheme}://{}.{host}/{encoded_key}", stage_info.bucket)
        } else {
            format!("{scheme}://{host}/{}/{encoded_key}", stage_info.bucket)
        };
    }

    // Strategy 3: virtual host
    if stage_info.use_virtual_url {
        return format!(
            "https://{}.storage.googleapis.com/{encoded_key}",
            stage_info.bucket
        );
    }

    // Strategy 4: regional
    if stage_info.use_regional_url {
        return format!(
            "https://storage.{}.rep.googleapis.com/{}/{encoded_key}",
            stage_info.region.to_lowercase(),
            stage_info.bucket
        );
    }

    // Strategy 5: default
    format!(
        "https://storage.googleapis.com/{}/{encoded_key}",
        stage_info.bucket
    )
}

fn try_get_header(
    headers: &reqwest::header::HeaderMap,
    name: &str,
) -> Result<Option<String>, GcsDownloadError> {
    match headers.get(name) {
        Some(value) => {
            let s = value
                .to_str()
                .context(gcs_download_error::InvalidHeaderValueSnafu)?;
            Ok(Some(s.to_string()))
        }
        None => Ok(None),
    }
}

/// Downloads a file from GCS, streams the response body without buffering the
/// full ciphertext in memory, and returns a [`CloudStreamingDownload`] that the
/// caller can use to read the body via a sync `Read` interface.
///
/// This is the internal streaming path used by `mod.rs`'s `download_single_file`.
/// The public `download_from_gcs` keeps the old `DownloadResponse` shape for
/// the integration-test / retry-test surface.
///
/// The body is streamed from the HTTP response through a tokio-spawned producer
/// task into a `tokio::sync::mpsc::channel`. `StreamReader` consumes from the
/// channel via `blocking_recv`, implementing `Read` so `decrypt_ciphertext_to_writer`
/// (which is sync) can consume the body from inside `spawn_blocking` without
/// blocking an async runtime worker.
///
/// `pub` so the cfg-gated `file_manager::internal` re-export in `mod.rs`
/// can surface it to integration tests via `pub use`; the parent module
/// `gcs_transfer` is itself private, so this is not part of the crate's public API.
///
/// Every argument is a distinct input (stage identity, filename, presigned-URL
/// override, retry policy, per-file index for logging, multipart params, the
/// refresh hook, and where to spill the body) mirroring the other cloud
/// download entry points' presigned-url + refresh + multipart surface.
#[cfg(any(test, feature = "test-utils"))]
#[allow(clippy::too_many_arguments)]
pub async fn download_from_gcs_streaming(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<CloudStreamingDownload, GcsDownloadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    download_from_gcs_streaming_admitted(
        stage_info,
        filename,
        per_file_presigned_url,
        policy,
        per_file_index,
        multipart,
        unsafe_file_write,
        spill_target,
        tx,
        transfer,
        deadline,
        permit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_from_gcs_streaming_admitted(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<CloudStreamingDownload, GcsDownloadError> {
    let using_presigned_url =
        per_file_presigned_url.is_some() || stage_info.presigned_url.is_some();
    let file_permit = if !using_presigned_url {
        match gcs_try_ranged_download(
            stage_info,
            filename,
            policy,
            multipart,
            unsafe_file_write,
            spill_target,
            tx,
            transfer,
            deadline,
            file_permit,
        )
        .await?
        {
            GcsRangedChoice::Assembled(ranged) => return Ok(ranged),
            GcsRangedChoice::Fallthrough(permit) => permit,
        }
    } else {
        file_permit
    };
    // else: presigned session, or object below the threshold / size not
    // probeable — fall through to the single streamed GET below.

    gcs_get_streaming_admitted(
        stage_info,
        filename,
        per_file_presigned_url,
        policy,
        per_file_index,
        tx,
        deadline,
        file_permit,
    )
    .await
}

/// Single unranged streaming GET against GCS — the zero-disk path's entry
/// point (mirrors [`azure_transfer::azure_get_streaming`]). Always issues one
/// GET straight off the network, so the result always carries a
/// `producer_abort`, never a spilled body. [`download_from_gcs_streaming`]
/// delegates here for its non-ranged fall-through; [`super::open_gcs_download_stream`]
/// calls it directly to guarantee the single-GET body zero-disk needs.
pub(super) async fn gcs_get_streaming(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
) -> Result<CloudStreamingDownload, GcsDownloadError> {
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline
        .acquire(transfer, RequestKind::WholeObjectGet)
        .await?;
    gcs_get_streaming_admitted(
        stage_info,
        filename,
        per_file_presigned_url,
        policy,
        per_file_index,
        tx,
        deadline,
        permit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn gcs_get_streaming_admitted(
    stage_info: &StageInfo,
    filename: &str,
    per_file_presigned_url: Option<&str>,
    policy: &RetryPolicy,
    per_file_index: usize,
    tx: TransferCtx<'_>,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<CloudStreamingDownload, GcsDownloadError> {
    let response = gcs_get_with_refresh(
        stage_info,
        filename,
        per_file_presigned_url,
        policy,
        per_file_index,
        tx,
        deadline,
        &file_permit,
    )
    .await?;

    let headers = response.headers();
    let digest = try_get_header(headers, GCS_META_SFC_DIGEST)?;

    let file_metadata = match try_get_header(headers, GCS_META_ENCRYPTIONDATA)? {
        Some(encryption_data_str) => {
            let enc_data: EncryptionData = serde_json::from_str(&encryption_data_str)
                .context(gcs_download_error::DeserializationSnafu)?;

            let mat_desc_str = try_get_header(headers, GCS_META_MATDESC)?.context(
                gcs_download_error::MissingMetadataSnafu {
                    field: GCS_META_MATDESC,
                },
            )?;
            let material_desc: MaterialDescription = serde_json::from_str(&mat_desc_str)
                .context(gcs_download_error::DeserializationSnafu)?;

            Some(EncryptedFileMetadata {
                encrypted_key: enc_data.wrapped_content_key.encrypted_key,
                iv: enc_data.content_encryption_iv,
                material_desc,
            })
        }
        None => None,
    };

    Ok(CloudStreamingDownload::from_admitted_reqwest_response(
        response,
        file_permit,
        digest,
        file_metadata,
    ))
}

/// Parses the `sfc-digest` and (for CSE) the `encryptiondata` / `matdesc` GCS
/// user-metadata headers into a [`CseDownloadInfo`] — `Some` when the object
/// carries encryption headers (with or without a digest), `None` otherwise.
/// Shared by the single streamed GET and the ranged-download path.
fn parse_gcs_cse_info(
    headers: &reqwest::header::HeaderMap,
) -> Result<Option<CseDownloadInfo>, GcsDownloadError> {
    let digest = try_get_header(headers, GCS_META_SFC_DIGEST)?;
    let Some(encryption_data_str) = try_get_header(headers, GCS_META_ENCRYPTIONDATA)? else {
        return Ok(None);
    };
    let enc_data: EncryptionData = serde_json::from_str(&encryption_data_str)
        .context(gcs_download_error::DeserializationSnafu)?;

    let mat_desc_str = try_get_header(headers, GCS_META_MATDESC)?.context(
        gcs_download_error::MissingMetadataSnafu {
            field: GCS_META_MATDESC,
        },
    )?;
    let material_desc: MaterialDescription =
        serde_json::from_str(&mat_desc_str).context(gcs_download_error::DeserializationSnafu)?;

    Ok(Some(CseDownloadInfo {
        metadata: EncryptedFileMetadata {
            encrypted_key: enc_data.wrapped_content_key.encrypted_key,
            iv: enc_data.content_encryption_iv,
            material_desc,
        },
        digest,
    }))
}

enum GcsRangedChoice {
    Assembled(CloudStreamingDownload),
    Fallthrough(RequestPermit),
}

struct GcsRangedHead {
    content_length: u64,
    cse_info: Option<CseDownloadInfo>,
}

/// On the access-token path, probe the object via HEAD and — when it is at/above
/// the multipart threshold — fetch it with parallel ranged GETs into a tempfile,
/// returning a [`CloudStreamingDownload`] backed by that tempfile. Returns
/// `Fallthrough` to mean "use the single streamed GET" (object below
/// the threshold, or the HEAD couldn't determine a usable size). A 401 from
/// either HEAD or a ranged GET rotates credentials and retries that phase.
#[allow(clippy::too_many_arguments)]
async fn gcs_try_ranged_download(
    stage_info: &StageInfo,
    filename: &str,
    policy: &RetryPolicy,
    multipart: MultipartParams,
    unsafe_file_write: bool,
    spill_target: cloud_http::CloudSpillTarget<'_>,
    tx: TransferCtx<'_>,
    transfer: &TransferOp,
    deadline: Deadline,
    file_permit: RequestPermit,
) -> Result<GcsRangedChoice, GcsDownloadError> {
    let client = create_gcs_client(
        stage_info,
        tx.http_client
            .and_then(cloud_http::StorageHttpClient::reqwest),
    )
    .await?;
    let key = format!("{}{filename}", stage_info.key_prefix);

    let head = {
        let permit = &file_permit;
        let make_attempt = |base: &StageInfo| {
            let base = base.clone();
            let key = key.clone();
            let client = client.clone();
            move |snapshot: super::types::StageInfoSnapshot| {
                let stage_info = base.with_snapshot(snapshot);
                let key = key.clone();
                let client = client.clone();
                async move {
                    let (url, token) = resolve_url_and_token(&stage_info, &key, None)
                        .map_err(map_gcs_request_error_for_attempt)?;
                    let Some(token) = token else {
                        return Ok(None);
                    };
                    let sized = gcs_ranged_head_attempt(
                        &client, &url, token, multipart, policy, deadline, permit,
                    )
                    .await?;
                    Ok(sized.map(|(content_length, cse_info)| GcsRangedHead {
                        content_length,
                        cse_info,
                    }))
                }
            }
        };

        run_gcs_with_token_refresh(
            tx.refresher,
            stage_info,
            |e| gcs_download_error::StageInfoRefreshSnafu.into_error(e),
            make_attempt(stage_info),
        )
        .await?
    };

    let Some(head) = head else {
        return Ok(GcsRangedChoice::Fallthrough(file_permit));
    };

    let chunk_size = multipart::compute_part_size(head.content_length, &MultipartConfig::GCS)
        .map_err(|e| {
            gcs_download_error::FileTooLargeSnafu {
                detail: e.to_string(),
            }
            .build()
        })?;

    tracing::debug!(
        "GCS ranged download: content_length={} chunk_size={chunk_size} \
         concurrency={}",
        head.content_length,
        multipart.concurrency
    );
    drop(file_permit);
    let spilled = {
        let make_attempt = |base: &StageInfo| {
            let base = base.clone();
            let key = key.clone();
            let client = client.clone();
            move |snapshot: super::types::StageInfoSnapshot| {
                let stage_info = base.with_snapshot(snapshot);
                let key = key.clone();
                let client = client.clone();
                async move {
                    let (url, token) = resolve_url_and_token(&stage_info, &key, None)
                        .map_err(map_gcs_request_error_for_attempt)?;
                    let token = token
                        .ok_or(GcsRequestError::MissingGcsCredentials)
                        .map_err(map_gcs_request_error_for_attempt)?;
                    gcs_range_download(
                        &client,
                        &url,
                        token,
                        head.content_length,
                        chunk_size,
                        multipart,
                        policy,
                        unsafe_file_write,
                        spill_target,
                        transfer,
                    )
                    .await
                    .map_err(map_gcs_request_error_for_attempt)
                }
            }
        };

        run_gcs_with_token_refresh(
            tx.refresher,
            stage_info,
            |e| gcs_download_error::StageInfoRefreshSnafu.into_error(e),
            make_attempt(stage_info),
        )
        .await?
    };

    Ok(GcsRangedChoice::Assembled(CloudStreamingDownload {
        cloud_byte_count: head.content_length as i64,
        cse_info: head.cse_info,
        cloud_bytes_read: Arc::new(AtomicU64::new(0)),
        body: cloud_http::CloudDownloadBody::Spilled(spilled),
    }))
}

async fn gcs_ranged_head_attempt(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    deadline: Deadline,
    file_permit: &RequestPermit,
) -> Result<Option<(u64, Option<CseDownloadInfo>)>, GcsAttemptError<GcsDownloadError>> {
    let head_result = cloud_http::run_within_deadline(
        policy,
        deadline,
        file_permit,
        |elapsed, budget| GcsRequestError::DeadlineExceeded { elapsed, budget },
        |remaining_policy| async move {
            gcs_request_with_retry(
                || client.head(url).bearer_auth(token),
                Method::HEAD,
                &remaining_policy,
            )
            .await
        },
    )
    .await;
    let head = match head_result {
        Ok(resp) => resp,
        Err(GcsRequestError::TokenExpired) => {
            return Err(GcsAttemptError::TokenExpired);
        }
        Err(err @ GcsRequestError::Admission { .. })
        | Err(err @ GcsRequestError::DeadlineExceeded { .. }) => {
            return Err(GcsAttemptError::Other(err.into()));
        }
        Err(_) => return Ok(None),
    };

    let Some(content_length) = head
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return Ok(None);
    };
    if !multipart.should_chunk(content_length) {
        return Ok(None);
    }

    let cse_info = parse_gcs_cse_info(head.headers()).map_err(GcsAttemptError::Other)?;
    Ok(Some((content_length, cse_info)))
}

/// Downloads the object with parallel ranged GETs into a pre-allocated file,
/// returning the assembled [`CloudSpilledBody`](cloud_http::CloudSpilledBody).
/// Ranges are fetched up to `concurrency` at a time and written at their
/// absolute offset (`pwrite`), so out-of-order completion is fine. Thin
/// wrapper around the shared [`cloud_http::assemble_ranged_download`] helper.
///
/// Every argument is a distinct input (connection + request identity, the
/// object's size and chosen chunk size, how many ranges to fetch at once, the
/// retry policy, the spill target, and output-file permissions); S3/Azure omit
/// a separate bearer `token` argument because auth rides in the SDK client or
/// SAS URL respectively.
#[allow(clippy::too_many_arguments)]
async fn gcs_range_download(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    content_length: u64,
    chunk_size: u64,
    multipart: MultipartParams,
    policy: &RetryPolicy,
    unsafe_file_write: bool,
    target: cloud_http::CloudSpillTarget<'_>,
    transfer: &TransferOp,
) -> Result<cloud_http::CloudSpilledBody, GcsRequestError> {
    let mk_temp_err = |detail: String| GcsRequestError::TempFile { detail };
    // Kept distinct from mk_temp_err so a 206-vs-200 truncation surfaces as the
    // specific RangeNotHonored variant GCS already distinguishes from a generic
    // temp-file failure (S3/Azure don't make this distinction and pass the same
    // closure for both parameters).
    let mk_range_err = |detail: String| GcsRequestError::RangeNotHonored { detail };

    cloud_http::assemble_ranged_download(
        content_length,
        chunk_size,
        multipart.concurrency,
        target,
        unsafe_file_write,
        mk_temp_err,
        mk_range_err,
        move |range| async move {
            gcs_get_range(client, url, token, &range, policy, transfer).await
        },
    )
    .await
}

/// Ranged GET of `[range.start, range.end]`, returning the body bytes. 401
/// surfaces as `GcsRequestError::TokenExpired` via `gcs_request_with_retry`.
async fn gcs_get_range(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    range: &multipart::DownloadRange,
    policy: &RetryPolicy,
    transfer: &TransferOp,
) -> Result<Bytes, GcsRequestError> {
    let range_header = format!("bytes={}-{}", range.start, range.end);
    let deadline = Deadline::from_budget(policy.max_elapsed);
    let permit = deadline.acquire(transfer, RequestKind::RangedGet).await?;
    let bytes = cloud_http::run_within_deadline(
        policy,
        deadline,
        &permit,
        |elapsed, budget| GcsRequestError::DeadlineExceeded { elapsed, budget },
        |remaining_policy| async move {
            let resp = gcs_request_with_retry(
                || {
                    client
                        .get(url)
                        .bearer_auth(token)
                        .header(reqwest::header::RANGE, &range_header)
                },
                Method::GET,
                &remaining_policy,
            )
            .await?;
            resp.bytes()
                .await
                .map_err(|source| GcsRequestError::Http { source })
        },
    )
    .await?;
    // The 206-vs-200 / truncation guard (bytes.len() == expected) lives in the
    // shared cloud_http::assemble_ranged_download, applied uniformly to all clouds.
    Ok(bytes)
}

// --- Reactive recovery scaffolding (mirror s3_transfer.rs) ---

/// Internal error type for one attempt of a GCS operation. The `TokenExpired`
/// arm is the recoverable signal `should_refresh` matches on in
/// `GcsTokenRefresher`; everything else lives in `Other`. Mirrors
/// `S3AttemptError` — stays internal so `GcsUploadError` / `GcsDownloadError`
/// retain their public-API shape.
#[derive(Debug)]
enum GcsAttemptError<E> {
    TokenExpired,
    Other(E),
}

/// Maps the internal `GcsRequestError` into a per-attempt error so the token
/// refresh loop can catch 401 separately from everything else. Anything that
/// isn't 401 — including the new reactive 400 (presigned-URL expired) — goes
/// through `Other`, so the outer 400-handling loop in
/// `upload_to_gcs_or_skip` / `download_from_gcs` can match on it.
fn map_gcs_request_error_for_attempt<E: From<GcsRequestError>>(
    err: GcsRequestError,
) -> GcsAttemptError<E> {
    match err {
        GcsRequestError::TokenExpired => GcsAttemptError::TokenExpired,
        other => GcsAttemptError::Other(E::from(other)),
    }
}

/// GCS token-refresh implementation of the generic [`Refresher`] trait.
/// Mirrors `S3StsRefresher` in `s3_transfer.rs`: drives the retry loop in
/// `execute_with_refresh` by reading creds from a `StageInfoRefresher`'s
/// shared cache and asking it to rotate when GCS returns 401.
///
/// Tracks the last bearer token handed out so a refresh that doesn't
/// Forwards `refresh` to the shared `StageInfoRefresher` coordinator, which
/// handles coalescing and single-flight. The generation-based return value
/// encodes whether a real rotation occurred.
struct GcsTokenRefresher<'a, E, W> {
    refresher: &'a dyn StageInfoRefresher,
    map_refresh_err: W,
    observed: Instant,
    _marker: PhantomData<fn() -> E>,
}

impl<'a, E, W> GcsTokenRefresher<'a, E, W>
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

impl<'a, E, W> Refresher<super::types::StageInfoSnapshot, GcsAttemptError<E>>
    for GcsTokenRefresher<'a, E, W>
where
    E: Send,
    W: Fn(StageInfoRefreshError) -> E + Send,
{
    fn current(
        &mut self,
    ) -> crate::refresh::RefreshFuture<
        '_,
        Result<super::types::StageInfoSnapshot, GcsAttemptError<E>>,
    > {
        let snap = self.refresher.cache().snapshot();
        Box::pin(async move { Ok(snap) })
    }

    fn should_refresh(&self, err: &GcsAttemptError<E>) -> bool {
        matches!(err, GcsAttemptError::TokenExpired)
    }

    fn refresh(&mut self) -> crate::refresh::RefreshFuture<'_, Result<bool, GcsAttemptError<E>>> {
        Box::pin(async move {
            tracing::info!("GCS hit 401; refreshing stage info (creds)");
            let new_gen = self
                .refresher
                .refresh(self.observed)
                .await
                .map_err(|e| GcsAttemptError::Other((self.map_refresh_err)(e)))?;
            let advanced = new_gen > self.observed;
            self.observed = new_gen;
            Ok(advanced)
        })
    }
}

/// Runs `attempt` once (no refresher) or in a refresh-retry loop (with
/// refresher), folding `GcsAttemptError<E>` back to `E` at the boundary so
/// callers see a uniform error type. With no refresher, a `TokenExpired`
/// outcome surfaces as `E::from(GcsRequestError::TokenExpired)` — identical
/// to today's pre-refresher behavior. Mirrors `run_s3_with_sts_refresh`.
///
/// `initial_stage_info` seeds the snapshot handed to the first `attempt`
/// invocation in the no-refresher branch, so the legacy path keeps reading
/// the caller's original creds and presigned_url.
async fn run_gcs_with_token_refresh<F, Fut, T, E>(
    refresher: Option<&dyn StageInfoRefresher>,
    initial_stage_info: &StageInfo,
    map_refresh_err: impl Fn(StageInfoRefreshError) -> E + Send,
    attempt: F,
) -> Result<T, E>
where
    F: Fn(super::types::StageInfoSnapshot) -> Fut,
    Fut: Future<Output = Result<T, GcsAttemptError<E>>>,
    E: Send + From<GcsRequestError>,
{
    let outcome = match refresher {
        Some(r) => {
            let mut token_refresher = GcsTokenRefresher::new(r, map_refresh_err);
            execute_with_refresh(&mut token_refresher, attempt).await
        }
        None => {
            // No refresher: a `TokenExpired` from the attempt has no
            // recovery path; surface it as today's `TokenExpired` (preserved
            // by the post-loop mapper below). Seed the snapshot from the
            // caller's stage_info so `with_snapshot` overlay is a no-op on
            // the legacy path.
            let snapshot = super::types::StageInfoSnapshot {
                creds: initial_stage_info.creds.clone(),
                presigned_url: initial_stage_info.presigned_url.clone(),
                presigned_urls: None,
            };
            attempt(snapshot).await
        }
    };
    outcome.map_err(|e| match e {
        GcsAttemptError::Other(err) => err,
        GcsAttemptError::TokenExpired => E::from(GcsRequestError::TokenExpired),
    })
}

// --- Error types ---

/// Internal error for shared helpers (retry, client creation, URL resolution,
/// upload-time metadata serialization). Converted into `GcsUploadError` or
/// `GcsDownloadError` via `From` impls.
#[derive(Debug, Snafu)]
enum GcsRequestError {
    #[snafu(display("Failed to read upload source data"))]
    SourceIo { source: std::io::Error },
    #[snafu(display("GCS HTTP error"))]
    Http { source: reqwest::Error },
    #[snafu(display("GCS request failed: HTTP {status_code}: {body}"))]
    GcsHttp { status_code: u16, body: String },
    #[snafu(display("GCS access token expired"))]
    TokenExpired,
    #[snafu(display("GCS presigned URL expired"))]
    PresignedUrlExpired,
    #[snafu(display("Missing GCS credentials"))]
    MissingGcsCredentials,
    #[snafu(display(
        "GCS presigned URL does not authorize every x-goog-* header required by a conditional OVERWRITE=FALSE upload"
    ))]
    ConditionalCreateUnsupported,
    #[snafu(display("GCS retry exhausted: {detail}"))]
    RetryExhausted { detail: String },
    #[snafu(display("Object too large to upload to GCS: {detail}"))]
    FileTooLarge { detail: String },
    #[snafu(display("GCS upload deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded { elapsed: Duration, budget: Duration },
    #[snafu(display("GCS upload transfer admission refused"))]
    Admission {
        source: crate::governor::AcquireError,
    },
    #[snafu(display("GCS client setup failed: {detail}"))]
    ClientSetup { detail: String },
    #[snafu(display("Failed to serialize GCS metadata"))]
    Serialization { source: serde_json::Error },
    #[snafu(display("Failed to stage GCS ranged download to a temp file: {detail}"))]
    TempFile { detail: String },
    #[snafu(display("GCS endpoint did not honor Range header: {detail}"))]
    RangeNotHonored { detail: String },
}

impl From<AcquireWaitError> for GcsRequestError {
    fn from(err: AcquireWaitError) -> Self {
        match err {
            AcquireWaitError::Acquire(source) => Self::Admission { source },
            AcquireWaitError::DeadlineExceeded { elapsed, budget } => {
                Self::DeadlineExceeded { elapsed, budget }
            }
        }
    }
}

impl From<GcsRequestError> for GcsUploadError {
    fn from(e: GcsRequestError) -> Self {
        match e {
            GcsRequestError::SourceIo { source } => {
                gcs_upload_error::SourceIoSnafu.into_error(source)
            }
            GcsRequestError::Http { source } => gcs_upload_error::HttpSnafu.into_error(source),
            GcsRequestError::GcsHttp { status_code, body } => {
                gcs_upload_error::GcsHttpSnafu { status_code, body }.build()
            }
            GcsRequestError::TokenExpired => gcs_upload_error::TokenExpiredSnafu.build(),
            GcsRequestError::PresignedUrlExpired => {
                gcs_upload_error::PresignedUrlExpiredSnafu.build()
            }
            GcsRequestError::MissingGcsCredentials => {
                gcs_upload_error::MissingGcsCredentialsSnafu.build()
            }
            GcsRequestError::ConditionalCreateUnsupported => {
                gcs_upload_error::ConditionalCreateUnsupportedSnafu.build()
            }
            GcsRequestError::RetryExhausted { detail } => {
                gcs_upload_error::RetryExhaustedSnafu { detail }.build()
            }
            GcsRequestError::FileTooLarge { detail } => {
                gcs_upload_error::FileTooLargeSnafu { detail }.build()
            }
            GcsRequestError::DeadlineExceeded { elapsed, budget } => {
                gcs_upload_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
            GcsRequestError::Admission { source } => {
                gcs_upload_error::AdmissionSnafu.into_error(source)
            }
            GcsRequestError::ClientSetup { detail } => {
                gcs_upload_error::ClientSetupFailedSnafu { detail }.build()
            }
            GcsRequestError::Serialization { source } => {
                gcs_upload_error::SerializationSnafu.into_error(source)
            }
            // TempFile is download-only; map to a generic upload error so the
            // conversion stays total (it cannot actually occur on upload).
            GcsRequestError::TempFile { detail } => {
                gcs_upload_error::RetryExhaustedSnafu { detail }.build()
            }
            // RangeNotHonored is download-only; map to a generic upload error so
            // the conversion stays total (it cannot actually occur on upload).
            GcsRequestError::RangeNotHonored { detail } => {
                gcs_upload_error::RetryExhaustedSnafu { detail }.build()
            }
        }
    }
}

impl From<GcsRequestError> for GcsDownloadError {
    fn from(e: GcsRequestError) -> Self {
        match e {
            // SourceIo is upload-only (reading the PUT body); if it ever fires on
            // the download path it's a logic bug, but we still need a total mapping.
            GcsRequestError::SourceIo { source } => gcs_download_error::RetryExhaustedSnafu {
                detail: format!("unexpected upload-source IO error on download path: {source}"),
            }
            .build(),
            GcsRequestError::Http { source } => gcs_download_error::HttpSnafu.into_error(source),
            GcsRequestError::GcsHttp { status_code, body } => {
                gcs_download_error::GcsHttpSnafu { status_code, body }.build()
            }
            GcsRequestError::TokenExpired => gcs_download_error::TokenExpiredSnafu.build(),
            GcsRequestError::PresignedUrlExpired => {
                gcs_download_error::PresignedUrlExpiredSnafu.build()
            }
            GcsRequestError::MissingGcsCredentials => {
                gcs_download_error::MissingGcsCredentialsSnafu.build()
            }
            // Only the upload path requests conditional creation, so this arm is
            // unreachable. The shared `GcsRequestError` still forces a download
            // mapping, and no download variant describes it, so the detail names
            // it as an internal invariant instead of a retry that never happened.
            GcsRequestError::ConditionalCreateUnsupported => {
                gcs_download_error::RetryExhaustedSnafu {
                    detail: "internal: upload-only ConditionalCreateUnsupported reached the \
                             download error mapping"
                        .to_string(),
                }
                .build()
            }
            GcsRequestError::RetryExhausted { detail } => {
                gcs_download_error::RetryExhaustedSnafu { detail }.build()
            }
            GcsRequestError::FileTooLarge { detail } => {
                gcs_download_error::FileTooLargeSnafu { detail }.build()
            }
            GcsRequestError::DeadlineExceeded { elapsed, budget } => {
                gcs_download_error::DeadlineExceededSnafu { elapsed, budget }.build()
            }
            GcsRequestError::Admission { source } => {
                gcs_download_error::AdmissionSnafu.into_error(source)
            }
            GcsRequestError::ClientSetup { detail } => {
                gcs_download_error::ClientSetupFailedSnafu { detail }.build()
            }
            // Serialization is upload-only; if it ever fires on the download
            // path it's a logic bug, but we still need a total mapping.
            GcsRequestError::Serialization { source } => {
                gcs_download_error::DeserializationSnafu.into_error(source)
            }
            GcsRequestError::TempFile { detail } => {
                gcs_download_error::TempFileSnafu { detail }.build()
            }
            GcsRequestError::RangeNotHonored { detail } => {
                gcs_download_error::RangeNotHonoredSnafu { detail }.build()
            }
        }
    }
}

impl From<AcquireWaitError> for GcsUploadError {
    fn from(err: AcquireWaitError) -> Self {
        GcsRequestError::from(err).into()
    }
}

impl From<AcquireWaitError> for GcsDownloadError {
    fn from(err: AcquireWaitError) -> Self {
        GcsRequestError::from(err).into()
    }
}

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum GcsUploadError {
    #[snafu(display("Failed to read upload source data"))]
    SourceIo {
        source: std::io::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS HTTP error"))]
    Http {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS request failed: HTTP {status_code}: {body}"))]
    GcsHttp {
        status_code: u16,
        body: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS access token expired"))]
    TokenExpired {
        #[snafu(implicit)]
        location: Location,
    },
    /// The presigned URL for this file expired and a refresh attempt did not
    /// yield a working replacement (second consecutive 400). Mirrors Python's
    /// two-strike guard in `gcs_storage_client.py`.
    #[snafu(display("GCS presigned URL expired and refresh did not produce a working URL"))]
    PresignedUrlExpired {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to serialize GCS metadata"))]
    Serialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing GCS credentials"))]
    MissingGcsCredentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "GCS presigned URL does not authorize every x-goog-* header required by a conditional OVERWRITE=FALSE upload"
    ))]
    ConditionalCreateUnsupported {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS retry exhausted: {detail}"))]
    RetryExhausted {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS upload deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS upload transfer admission refused"))]
    Admission {
        source: crate::governor::AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Object too large to upload to GCS: {detail}"))]
    FileTooLarge {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS client setup failed: {detail}"))]
    ClientSetupFailed {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh GCS stage info after recoverable error"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
}

#[derive(Snafu, Debug, error_trace::ErrorTrace)]
#[snafu(module)]
pub enum GcsDownloadError {
    #[snafu(display("GCS HTTP error"))]
    Http {
        source: reqwest::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS request failed: HTTP {status_code}: {body}"))]
    GcsHttp {
        status_code: u16,
        body: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS access token expired"))]
    TokenExpired {
        #[snafu(implicit)]
        location: Location,
    },
    /// The presigned URL for this file expired and a refresh attempt did not
    /// yield a working replacement.
    #[snafu(display("GCS presigned URL expired and refresh did not produce a working URL"))]
    PresignedUrlExpired {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to deserialize GCS metadata"))]
    Deserialization {
        source: serde_json::Error,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing GCS metadata: {field}"))]
    MissingMetadata {
        field: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Invalid GCS header value"))]
    InvalidHeaderValue {
        source: reqwest::header::ToStrError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Missing GCS credentials"))]
    MissingGcsCredentials {
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS retry exhausted: {detail}"))]
    RetryExhausted {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS download deadline exceeded after {elapsed:?} (budget {budget:?})"))]
    DeadlineExceeded {
        elapsed: Duration,
        budget: Duration,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS download transfer admission refused"))]
    Admission {
        source: crate::governor::AcquireError,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Object too large to download from GCS: {detail}"))]
    FileTooLarge {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to stage GCS ranged download to a temp file: {detail}"))]
    TempFile {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS client setup failed: {detail}"))]
    ClientSetupFailed {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("Failed to refresh GCS stage info after recoverable error"))]
    StageInfoRefresh {
        #[snafu(source(from(StageInfoRefreshError, Box::new)))]
        source: Box<StageInfoRefreshError>,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display(
        "GCS Content-Length mismatch: header announced {expected} bytes, received {actual}"
    ))]
    ContentLengthMismatch {
        expected: u64,
        actual: u64,
        #[snafu(implicit)]
        location: Location,
    },
    #[snafu(display("GCS endpoint did not honor Range header: {detail}"))]
    RangeNotHonored {
        detail: String,
        #[snafu(implicit)]
        location: Location,
    },
}

// --- Unit tests ---

#[cfg(test)]
mod tests {
    use super::super::governor_test_util::{
        notified_soon, start_stalled_206_range_server, wait_until,
    };
    use super::super::prepared_upload_with_digest;
    use super::*;
    use crate::config::param_registry::DEFAULT_PUT_GET_MAX_ATTEMPTS;
    use crate::config::retry::Jitter;
    use crate::file_manager::internal::gcs_test_retry_policy as test_policy;
    use crate::file_manager::types::{StageInfoCache, StageInfoSnapshot};
    use crate::governor::Governor;
    use crate::sensitive::SensitiveString;
    use bytes::Bytes;
    use std::io::Read as _;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::sync::Notify;

    fn base_policy() -> RetryPolicy {
        use crate::config::param_store::ParamStore;
        RetryPolicy::put_get(&ParamStore::new())
    }

    async fn start_stalled_body_server(
        body_stalled: Arc<Notify>,
        release_body: Arc<Notify>,
    ) -> String {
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
        format!("http://{address}/object")
    }

    // Zero-backoff test policy lives in `file_manager::internal` so the in-crate
    // and external integration tests share one definition that derives from the
    // production `gcs_retry_policy` (no drift). Aliased so call sites read
    // `test_policy(using_presigned_url, ..)`.
    fn make_stage_info(overrides: StageInfoOverrides) -> StageInfo {
        StageInfo {
            location_type: super::super::types::LocationType::Gcs,
            bucket: overrides.bucket.unwrap_or("my-bucket".to_string()),
            key_prefix: overrides.key_prefix.unwrap_or("prefix/".to_string()),
            region: overrides.region.unwrap_or("us-central1".to_string()),
            creds: overrides.creds.unwrap_or(CloudCredentials::Gcs {
                gcs_access_token: Some(SensitiveString::from("fake-token")),
            }),
            endpoint: overrides.endpoint,
            presigned_url: overrides.presigned_url,
            use_virtual_url: overrides.use_virtual_url,
            use_regional_url: overrides.use_regional_url,
            use_s3_regional_url: false,
            transport: crate::file_manager::StageTransport {
                tls_config: crate::tls::config::TlsConfig::default(),
                crl_manager: crate::crl::CrlManager::new().connection_crl(),
                root_store_provider: crate::tls::RootStoreProvider::new(),
                proxy_config: crate::tls::config::ProxyConfig::default(),
                transfer: crate::governor::Governor::new().register_command(1),
            },
            storage_account: None,
        }
    }

    #[derive(Default)]
    struct StageInfoOverrides {
        bucket: Option<String>,
        key_prefix: Option<String>,
        region: Option<String>,
        creds: Option<CloudCredentials>,
        endpoint: Option<String>,
        presigned_url: Option<String>,
        use_virtual_url: bool,
        use_regional_url: bool,
    }

    // ---------------------------------------------------------------
    // 1. URL construction strategies (matches ODBC test_unit_put_get_gcs.cpp)
    // ---------------------------------------------------------------

    #[test]
    fn url_default_strategy() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://storage.googleapis.com/my-bucket/file.csv.gz");
    }

    #[test]
    fn url_custom_endpoint() {
        // Matches ODBC test_gcs_override_endpoint
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("testendpoint.googleapis.com".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://testendpoint.googleapis.com/my-bucket/file.csv.gz"
        );
    }

    #[test]
    fn url_custom_endpoint_with_scheme() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("https://custom.example.com".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://custom.example.com/my-bucket/file.csv.gz");
    }

    #[test]
    fn url_virtual_host() {
        // Matches ODBC test_gcs_use_virtual_url
        let stage = make_stage_info(StageInfoOverrides {
            use_virtual_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://my-bucket.storage.googleapis.com/file.csv.gz");
    }

    #[test]
    fn url_regional() {
        // Matches ODBC test_gcs_use_regional_url
        let stage = make_stage_info(StageInfoOverrides {
            region: Some("testregion".to_string()),
            use_regional_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://storage.testregion.rep.googleapis.com/my-bucket/file.csv.gz"
        );
    }

    #[test]
    fn url_me_central2_forces_regional() {
        // Matches ODBC test_gcs_use_me2_region
        // Note: me-central2 forcing is done in query_response.rs TryFrom,
        // so here we just verify the regional URL is built correctly.
        let stage = make_stage_info(StageInfoOverrides {
            region: Some("me-central2".to_string()),
            use_regional_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://storage.me-central2.rep.googleapis.com/my-bucket/file.csv.gz"
        );
    }

    #[test]
    fn url_custom_endpoint_takes_precedence() {
        // Inputs follow ODBC test_gcs_all_endpoint_fields_enabled, which checks only that the
        // endpoint host wins; with `useVirtualUrl` this driver also puts the bucket in the host.
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("testendpoint.googleapis.com".to_string()),
            region: Some("testregion".to_string()),
            use_virtual_url: true,
            use_regional_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://my-bucket.testendpoint.googleapis.com/file.csv.gz"
        );
    }

    #[test]
    fn url_empty_endpoint_falls_through() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://storage.googleapis.com/my-bucket/file.csv.gz");
    }

    #[test]
    fn url_whitespace_only_endpoint_falls_back_to_default() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("   ".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://storage.googleapis.com/my-bucket/file.csv.gz");
    }

    #[test]
    fn url_virtual_style_bare_endpoint_puts_bucket_in_host() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("storage.googleapis.com".to_string()),
            use_virtual_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://my-bucket.storage.googleapis.com/file.csv.gz");
    }

    #[test]
    fn url_path_style_regional_bare_endpoint() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("storage.us-west1.rep.googleapis.com".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://storage.us-west1.rep.googleapis.com/my-bucket/file.csv.gz"
        );
    }

    #[test]
    fn url_virtual_style_regional_bare_endpoint() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("storage.us-west1.rep.googleapis.com".to_string()),
            use_virtual_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(
            url,
            "https://my-bucket.storage.us-west1.rep.googleapis.com/file.csv.gz"
        );
    }

    #[test]
    fn url_virtual_style_scheme_prefixed_endpoint_has_no_double_scheme() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("https://storage.googleapis.com".to_string()),
            use_virtual_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://my-bucket.storage.googleapis.com/file.csv.gz");
    }

    #[test]
    fn url_endpoint_trailing_slash_is_stripped() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("storage.googleapis.com/".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "file.csv.gz");
        assert_eq!(url, "https://storage.googleapis.com/my-bucket/file.csv.gz");
    }

    // ---------------------------------------------------------------
    // 2. Access token optionality (matches ODBC token vs presigned tests)
    // ---------------------------------------------------------------

    #[test]
    fn resolve_with_bearer_token() {
        // Matches ODBC test_simple_get_gcs_with_token
        let stage = make_stage_info(StageInfoOverrides::default());
        let (url, token) = resolve_url_and_token(&stage, "file.csv.gz", None).unwrap();
        assert_eq!(url, "https://storage.googleapis.com/my-bucket/file.csv.gz");
        assert_eq!(token, Some("fake-token"));
    }

    #[test]
    fn resolve_with_presigned_url() {
        // Matches ODBC test_simple_get_gcs_with_presignedurl. PUT-side
        // single presigned URL slot — preserved as Strategy 1 by step 2.2.
        let stage = make_stage_info(StageInfoOverrides {
            presigned_url: Some("https://faked.presigned.url".to_string()),
            ..Default::default()
        });
        let (url, token) = resolve_url_and_token(&stage, "file.csv.gz", None).unwrap();
        assert_eq!(url, "https://faked.presigned.url");
        assert!(token.is_none(), "presigned URL mode should not use a token");
    }

    #[test]
    fn resolve_per_file_presigned_url_wins_over_stage_info_presigned_url() {
        // Strategy 0 must beat Strategy 1: GS issues `data.presignedUrls[i]`
        // for this specific object on GCS GET, while `stageInfo.presignedUrl`
        // is the PUT-side single slot. See
        // `--gcp--/2.2-server_supplied_presigned_url_list_on_download.md`,
        // §4 "Mixed-mode stages" — matches Python's
        // `meta.presigned_url or stage_info.get("presignedUrl")` ordering in
        // `gcs_storage_client.py:77`.
        let stage = make_stage_info(StageInfoOverrides {
            presigned_url: Some("https://stage-info.presigned.url/put-slot".to_string()),
            ..Default::default()
        });
        let (url, token) = resolve_url_and_token(
            &stage,
            "file.csv.gz",
            Some("https://per-file.presigned.url/get-slot"),
        )
        .unwrap();
        assert_eq!(url, "https://per-file.presigned.url/get-slot");
        assert!(
            token.is_none(),
            "per-file presigned URL mode must not return a token"
        );
    }

    #[test]
    fn resolve_per_file_presigned_url_wins_over_bearer_token() {
        // Mixed mode: GS sometimes emits both `presignedUrls[]` and a token
        // during stage transitions. Per-file URL must still win — the URL is
        // object-scoped and the token is generic.
        let stage = make_stage_info(StageInfoOverrides::default());
        let (url, token) = resolve_url_and_token(
            &stage,
            "file.csv.gz",
            Some("https://per-file.presigned.url/get-slot"),
        )
        .unwrap();
        assert_eq!(url, "https://per-file.presigned.url/get-slot");
        assert!(
            token.is_none(),
            "per-file presigned URL mode must not return a token even when one is available"
        );
    }

    #[test]
    fn resolve_falls_back_to_stage_info_presigned_url_when_per_file_is_none() {
        // PUT path semantics must not regress: when no per-file URL is
        // supplied, `stage_info.presigned_url` is still honoured (Strategy
        // 1 — the original PUT-side single-slot path).
        let stage = make_stage_info(StageInfoOverrides {
            presigned_url: Some("https://stage-info.presigned.url/put-slot".to_string()),
            ..Default::default()
        });
        let (url, token) = resolve_url_and_token(&stage, "file.csv.gz", None).unwrap();
        assert_eq!(url, "https://stage-info.presigned.url/put-slot");
        assert!(token.is_none());
    }

    #[test]
    fn resolve_with_no_token_and_no_presigned_url_returns_error() {
        // When GCS_ACCESS_TOKEN is absent and no presigned URL, should error
        let stage = make_stage_info(StageInfoOverrides {
            creds: Some(CloudCredentials::Gcs {
                gcs_access_token: None,
            }),
            ..Default::default()
        });
        let result = resolve_url_and_token(&stage, "file.csv.gz", None);
        assert!(matches!(
            result,
            Err(GcsRequestError::MissingGcsCredentials)
        ));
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
        let result = resolve_url_and_token(&stage, "file.csv.gz", None);
        assert!(matches!(
            result,
            Err(GcsRequestError::MissingGcsCredentials)
        ));
    }

    // ---------------------------------------------------------------
    // 3. Retry policy configuration
    // ---------------------------------------------------------------

    #[test]
    fn gcs_retry_policy_includes_403() {
        let policy = gcs_retry_policy(false, &base_policy());
        assert!(
            policy.extra_retryable_statuses.contains(&403),
            "403 should be retryable for GCS (matches JDBC/ODBC)"
        );
    }

    #[test]
    fn gcs_retry_policy_includes_400_for_presigned_urls() {
        let policy = gcs_retry_policy(true, &base_policy());
        assert!(
            policy.extra_retryable_statuses.contains(&400),
            "400 should be retryable when using presigned URLs"
        );
    }

    #[test]
    fn gcs_retry_policy_excludes_400_without_presigned_urls() {
        let policy = gcs_retry_policy(false, &base_policy());
        assert!(
            !policy.extra_retryable_statuses.contains(&400),
            "400 should not be retryable without presigned URLs"
        );
    }

    #[test]
    fn gcs_retry_policy_preserves_user_configured_status_codes() {
        use crate::config::param_registry::param_names;
        use crate::config::param_store::ParamStore;
        use crate::config::settings::Setting;

        // A user-configured extra status code (via `retry_extra_status_codes`)
        // must survive the GCS-specific additions rather than being replaced.
        let mut params = ParamStore::new();
        params.insert(
            param_names::RETRY_EXTRA_STATUS_CODES.as_str().to_string(),
            Setting::String("404".to_string()),
        );
        let policy = gcs_retry_policy(true, &RetryPolicy::put_get(&params));

        assert!(
            policy.extra_retryable_statuses.contains(&404),
            "user-configured 404 should survive GCS policy construction"
        );
        assert!(
            policy.extra_retryable_statuses.contains(&403),
            "GCS should still add 403 on top of user-configured codes"
        );
    }

    // ---------------------------------------------------------------
    // 4. URL percent-encoding
    // ---------------------------------------------------------------

    #[test]
    fn percent_encode_preserves_normal_paths() {
        assert_eq!(
            percent_encode_path("prefix/file.csv.gz"),
            "prefix/file.csv.gz"
        );
    }

    #[test]
    fn percent_encode_encodes_spaces_and_special_chars() {
        assert_eq!(percent_encode_path("dir/my file.csv"), "dir/my%20file.csv");
        assert_eq!(percent_encode_path("path/a+b=c"), "path/a%2Bb%3Dc");
    }

    // ---------------------------------------------------------------
    // 5. Upload status enum
    // ---------------------------------------------------------------

    #[test]
    fn upload_status_display() {
        assert_eq!(UploadStatus::Uploaded.to_string(), "UPLOADED");
        assert_eq!(UploadStatus::Skipped.to_string(), "SKIPPED");
    }

    // ---------------------------------------------------------------
    // 6. Retry policy budget
    // ---------------------------------------------------------------

    #[test]
    fn gcs_retry_policy_max_elapsed_exceeds_request_timeout() {
        let policy = gcs_retry_policy(false, &base_policy());
        assert_eq!(
            policy.max_elapsed,
            Some(Duration::from_secs(600)),
            "max_elapsed must exceed REQUEST_TIMEOUT_SECS (300s)"
        );
        assert!(
            policy.max_elapsed > Some(Duration::from_secs(cloud_http::REQUEST_TIMEOUT_SECS)),
            "retry budget must be larger than a single request timeout"
        );
    }

    #[test]
    fn gcs_retry_policy_max_attempts() {
        let mut base = base_policy();
        base.max_attempts = 25;
        assert_eq!(gcs_retry_policy(false, &base).max_attempts, 25);
        base.max_attempts = 1;
        assert_eq!(gcs_retry_policy(false, &base).max_attempts, 1);
    }

    #[test]
    fn gcs_retry_policy_backoff_bounds() {
        let p = gcs_retry_policy(false, &base_policy());
        assert_eq!(p.backoff.base, Duration::from_millis(250));
        assert_eq!(p.backoff.cap, Duration::from_secs(16));
        assert_eq!(p.backoff.factor, 2.0);
        assert!(matches!(p.backoff.jitter, Jitter::Decorrelated));
    }

    #[test]
    fn without_400_drops_400_and_keeps_403() {
        let p = without_400(&gcs_retry_policy(true, &base_policy()));
        assert!(!p.extra_retryable_statuses.contains(&400));
        assert!(p.extra_retryable_statuses.contains(&403));
    }

    // ---------------------------------------------------------------
    // 7. Percent-encoding edge cases
    // ---------------------------------------------------------------

    #[test]
    fn percent_encode_empty_string() {
        assert_eq!(percent_encode_path(""), "");
    }

    #[test]
    fn percent_encode_unreserved_chars_pass_through() {
        // RFC 3986 unreserved: A-Z a-z 0-9 - _ . ~
        let unreserved = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~/";
        assert_eq!(percent_encode_path(unreserved), unreserved);
    }

    #[test]
    fn percent_encode_special_ascii_chars() {
        assert_eq!(percent_encode_path("@"), "%40");
        assert_eq!(percent_encode_path("#"), "%23");
        assert_eq!(percent_encode_path("!"), "%21");
        assert_eq!(percent_encode_path("$"), "%24");
        assert_eq!(percent_encode_path("&"), "%26");
        assert_eq!(percent_encode_path(" "), "%20");
        assert_eq!(percent_encode_path("%"), "%25");
    }

    #[test]
    fn percent_encode_multibyte_unicode() {
        // é is U+00E9, encoded as 0xC3 0xA9 in UTF-8
        assert_eq!(percent_encode_path("café.csv"), "caf%C3%A9.csv");
        // 日本 is multi-byte CJK
        assert_eq!(
            percent_encode_path("日本/data.csv"),
            "%E6%97%A5%E6%9C%AC/data.csv"
        );
    }

    #[test]
    fn percent_encode_preserves_slashes_in_paths() {
        assert_eq!(percent_encode_path("a/b/c/d.csv"), "a/b/c/d.csv");
    }

    // ---------------------------------------------------------------
    // 8. URL construction with special characters
    // ---------------------------------------------------------------

    #[test]
    fn url_default_encodes_special_chars_in_key() {
        let stage = make_stage_info(StageInfoOverrides::default());
        let url = build_gcs_url(&stage, "dir/my file (1).csv");
        assert_eq!(
            url,
            "https://storage.googleapis.com/my-bucket/dir/my%20file%20%281%29.csv"
        );
    }

    #[test]
    fn url_virtual_host_encodes_key() {
        let stage = make_stage_info(StageInfoOverrides {
            use_virtual_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "path/café.csv");
        assert_eq!(
            url,
            "https://my-bucket.storage.googleapis.com/path/caf%C3%A9.csv"
        );
    }

    #[test]
    fn url_regional_encodes_key() {
        let stage = make_stage_info(StageInfoOverrides {
            region: Some("us-east1".to_string()),
            use_regional_url: true,
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "a&b=c.csv");
        assert_eq!(
            url,
            "https://storage.us-east1.rep.googleapis.com/my-bucket/a%26b%3Dc.csv"
        );
    }

    #[test]
    fn url_custom_endpoint_encodes_key() {
        let stage = make_stage_info(StageInfoOverrides {
            endpoint: Some("custom.example.com".to_string()),
            ..Default::default()
        });
        let url = build_gcs_url(&stage, "dir/file name.csv");
        assert_eq!(
            url,
            "https://custom.example.com/my-bucket/dir/file%20name.csv"
        );
    }

    // ---------------------------------------------------------------
    // 9. try_get_header: missing vs invalid header values
    // ---------------------------------------------------------------

    #[test]
    fn try_get_header_missing_returns_ok_none() {
        let headers = reqwest::header::HeaderMap::new();
        let result = try_get_header(&headers, "x-missing").unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn try_get_header_valid_returns_ok_some() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-test", "hello".parse().unwrap());
        let result = try_get_header(&headers, "x-test").unwrap();
        assert_eq!(result, Some("hello".to_string()));
    }

    #[test]
    fn try_get_header_invalid_utf8_returns_error() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "x-bad",
            reqwest::header::HeaderValue::from_bytes(&[0x80, 0x81]).unwrap(),
        );
        let result = try_get_header(&headers, "x-bad");
        assert!(result.is_err(), "non-UTF8 header should produce an error");
        assert!(matches!(
            result.unwrap_err(),
            GcsDownloadError::InvalidHeaderValue { .. }
        ));
    }

    // ---------------------------------------------------------------
    // 10. GCS download metadata extraction
    // ---------------------------------------------------------------

    fn build_gcs_download_headers(
        encryption_data: Option<&str>,
        mat_desc: Option<&str>,
        digest: Option<&str>,
    ) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(v) = encryption_data {
            headers.insert(GCS_META_ENCRYPTIONDATA, v.parse().unwrap());
        }
        if let Some(v) = mat_desc {
            headers.insert(GCS_META_MATDESC, v.parse().unwrap());
        }
        if let Some(v) = digest {
            headers.insert(GCS_META_SFC_DIGEST, v.parse().unwrap());
        }
        headers
    }

    const VALID_ENCRYPTION_DATA: &str =
        r#"{"WrappedContentKey":{"EncryptedKey":"dGVzdA=="},"ContentEncryptionIV":"aXYxMjM0NTY="}"#;
    const VALID_MAT_DESC: &str = r#"{"smkId":"1","queryId":"qid","keySize":"128"}"#;

    #[test]
    fn gcs_metadata_sse_no_headers_returns_none() {
        let headers = build_gcs_download_headers(None, None, None);
        let digest = try_get_header(&headers, GCS_META_SFC_DIGEST).unwrap();
        let file_metadata = try_get_header(&headers, GCS_META_ENCRYPTIONDATA).unwrap();
        assert!(digest.is_none());
        assert!(file_metadata.is_none());
    }

    #[test]
    fn gcs_metadata_encrypted_all_headers_returns_metadata() {
        let headers = build_gcs_download_headers(
            Some(VALID_ENCRYPTION_DATA),
            Some(VALID_MAT_DESC),
            Some("sha256digest"),
        );

        let digest = try_get_header(&headers, GCS_META_SFC_DIGEST).unwrap();
        assert_eq!(digest, Some("sha256digest".to_string()));

        let enc_data_str = try_get_header(&headers, GCS_META_ENCRYPTIONDATA)
            .unwrap()
            .unwrap();
        let enc_data: serde_json::Value = serde_json::from_str(&enc_data_str).unwrap();

        let encrypted_key = enc_data["WrappedContentKey"]["EncryptedKey"]
            .as_str()
            .unwrap();
        assert_eq!(encrypted_key, "dGVzdA==");

        let iv = enc_data["ContentEncryptionIV"].as_str().unwrap();
        assert_eq!(iv, "aXYxMjM0NTY=");

        let mat_desc_str = try_get_header(&headers, GCS_META_MATDESC).unwrap().unwrap();
        let material_desc: MaterialDescription = serde_json::from_str(&mat_desc_str).unwrap();
        assert_eq!(material_desc.smk_id, "1");
    }

    #[test]
    fn gcs_metadata_encryptiondata_present_but_matdesc_missing_errors_in_download() {
        let headers = build_gcs_download_headers(Some(VALID_ENCRYPTION_DATA), None, Some("digest"));

        let enc_data_str = try_get_header(&headers, GCS_META_ENCRYPTIONDATA)
            .unwrap()
            .unwrap();
        assert!(!enc_data_str.is_empty());

        let mat_desc_result: Result<Option<String>, _> = try_get_header(&headers, GCS_META_MATDESC);
        assert!(
            mat_desc_result.unwrap().is_none(),
            "matdesc should be None when header is absent"
        );
    }

    #[test]
    fn gcs_metadata_malformed_encryptiondata_returns_deserialization_error() {
        let headers =
            build_gcs_download_headers(Some("not-valid-json"), Some(VALID_MAT_DESC), None);

        let enc_data_str = try_get_header(&headers, GCS_META_ENCRYPTIONDATA)
            .unwrap()
            .unwrap();
        let parse_result: Result<serde_json::Value, _> = serde_json::from_str(&enc_data_str);
        assert!(
            parse_result.is_err(),
            "malformed JSON should fail deserialization"
        );
    }

    // ---------------------------------------------------------------
    // 11. GcsTokenRefresher::should_refresh
    // Direct port of s3_transfer.rs:expired_token_code_is_detected /
    // other_aws_codes_are_not_treated_as_expired_token.
    // Guards that 400 and 403 (handled separately) do NOT trigger the
    // cred-rotation loop, only 401 (TokenExpired) does.
    // ---------------------------------------------------------------

    struct NoopRefresher {
        cache: StageInfoCache,
    }

    impl NoopRefresher {
        fn with_token(token: &str) -> Self {
            Self {
                cache: StageInfoCache::new(StageInfoSnapshot {
                    creds: CloudCredentials::Gcs {
                        gcs_access_token: Some(SensitiveString::from(token)),
                    },
                    presigned_url: None,
                    presigned_urls: None,
                }),
            }
        }
    }

    impl super::super::types::StageInfoRefresher for NoopRefresher {
        fn refresh(&self, _observed: std::time::Instant) -> super::super::types::RefreshFuture<'_> {
            // Noop: no rotation performed, so the generation is unchanged.
            let new_gen = self.cache.cached_at();
            Box::pin(async move { Ok(new_gen) })
        }

        fn refresh_url(
            &self,
            _current_upload_file: Option<&str>,
        ) -> super::super::types::RefreshFuture<'_> {
            Box::pin(async move { Ok(std::time::Instant::now()) })
        }

        fn cache(&self) -> &StageInfoCache {
            &self.cache
        }
    }

    #[test]
    fn gcs_token_refresher_should_refresh_matches_only_token_expired() {
        // The GcsTokenRefresher must treat only 401 (TokenExpired) as a
        // cred-rotation signal. 400 (presigned URL expiry, handled separately
        // by the outer 400-refresh loop) and 403 (access denied, not
        // recoverable by cred rotation) must not trigger the creds refresh
        // loop.
        let noop = NoopRefresher::with_token("tok");
        // Use unit type as E to isolate the should_refresh logic from error
        // conversions — the check dispatches only on the enum variant.
        let r: GcsTokenRefresher<'_, (), _> = GcsTokenRefresher::new(&noop, |_| ());

        assert!(
            r.should_refresh(&GcsAttemptError::TokenExpired),
            "TokenExpired (401) must trigger cred refresh"
        );
        assert!(
            !r.should_refresh(&GcsAttemptError::Other(())),
            "Other (400, 403, …) must NOT trigger cred refresh"
        );
    }

    // ---------------------------------------------------------------
    // `check_file_exists_gcs` — HEAD result + sfc-digest extraction
    //
    // Parity with Python connector `gcs_storage_client.get_file_header`
    // at `gcs_storage_client.py:338-419` and the skip block at
    // `storage_client.py:213-220`.
    // ---------------------------------------------------------------

    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// Builds a `StageInfo` whose URL strategy routes through the given
    /// custom endpoint (i.e. the wiremock server URI). Uses bearer-token
    /// auth so the HEAD path matches the production code paths exactly
    /// — the presigned-URL path is a peer, not a substitute (HEAD on a
    /// PUT-only presigned URL is typically rejected by real GCS so the
    /// existence-check is a no-op in that mode).
    fn make_stage_for_mock(endpoint: &str) -> StageInfo {
        make_stage_info(StageInfoOverrides {
            endpoint: Some(endpoint.to_string()),
            ..Default::default()
        })
    }

    fn authorization(req: &Request) -> &str {
        req.headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    fn policy_with_retryable_412(using_presigned_url: bool) -> RetryPolicy {
        let mut policy = test_policy(using_presigned_url, DEFAULT_PUT_GET_MAX_ATTEMPTS);
        policy.extra_retryable_statuses.insert(412);
        policy
    }

    async fn admitted_head(
        client: &reqwest::Client,
        url: &str,
        token: Option<&str>,
        policy: &RetryPolicy,
    ) -> Result<GcsHeadResult, GcsRequestError> {
        let transfer = TransferOp::isolated_for_tests();
        let deadline = Deadline::from_budget(policy.max_elapsed);
        let permit = deadline
            .acquire(&transfer, RequestKind::WholeObjectGet)
            .await
            .expect("test HEAD admission");
        check_file_exists_gcs(client, url, token, policy, deadline, &permit).await
    }

    #[tokio::test]
    async fn check_file_exists_gcs_returns_exists_with_digest_on_200_with_header() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, "dGVzdA=="))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        assert_eq!(
            result,
            GcsHeadResult::Found {
                digest: Some("dGVzdA==".to_string()),
            }
        );
    }

    #[tokio::test]
    async fn check_file_exists_gcs_returns_exists_no_digest_on_200_without_header() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        // Older objects (pre-`sfc-digest`-write era, libsfclient-S3-style
        // uploads, etc.) lack the header; the conservative fall-through
        // is `Found { digest: None }` so the digest comparison misses
        // and the upload proceeds. Matches Python
        // `meta.sha256_digest == file_header.digest` evaluating to
        // `Some(...) == None == false`.
        assert_eq!(result, GcsHeadResult::Found { digest: None });
    }

    #[tokio::test]
    async fn check_file_exists_gcs_returns_default_on_404() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        assert_eq!(result, GcsHeadResult::NotFound);
    }

    #[tokio::test]
    async fn check_file_exists_gcs_returns_default_on_403() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        // 403 indicates limited credentials (e.g. PUT-only); proceed
        // with upload rather than surface a hard error — the worst
        // case is one wasted PUT that GCS would also reject.
        assert_eq!(result, GcsHeadResult::NotFound);
    }

    #[tokio::test]
    async fn check_file_exists_gcs_returns_default_on_unexpected_status() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        assert_eq!(result, GcsHeadResult::NotFound);
    }

    #[tokio::test]
    async fn check_file_exists_gcs_drops_non_utf8_digest_header_silently() {
        // A non-UTF8 sfc-digest header must NOT poison the upload — we
        // surface `exists=true, digest=None` so the comparison misses
        // and the upload proceeds. Locks in the "never error out on a
        // malformed header" promise documented on `check_file_exists_gcs`.
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200).insert_header(
                GCS_META_SFC_DIGEST,
                reqwest::header::HeaderValue::from_bytes(&[0x80, 0x81]).unwrap(),
            ))
            .mount(&server)
            .await;

        let client = create_gcs_client(&make_stage_for_mock(&server.uri()), None)
            .await
            .unwrap();
        let url = format!("{}/my-bucket/prefix/file.csv", server.uri());
        let result = admitted_head(&client, &url, Some("token"), &test_policy(false, 1))
            .await
            .unwrap();

        assert_eq!(result, GcsHeadResult::Found { digest: None });
    }

    // ---------------------------------------------------------------
    // `upload_to_gcs_or_skip` — skip-on-content-match decision
    //
    // Decision order (shared with S3/Azure via `super::skip_upload_decision`):
    //   1. existence skip (gated on `!overwrite`)
    //   2. content-match skip (gated on `overwrite && skip_upload_on_content_match`)
    //   3. PUT
    //
    // Each test mounts a `HEAD` mock with a configurable response and a
    // `PUT` mock with `.expect(0)` or `.expect(1)` to assert the skip
    // path was (or wasn't) taken without relying on side effects. The
    // opt-out and no-HEAD tests at the end pin the flag-off behavior.
    // ---------------------------------------------------------------

    /// Constructs a CSE-shaped `PreparedUpload` — the only structural
    /// difference is that `cse` is `Some(_)`. The `digest` field drives the
    /// skip comparison; for both SSE and CSE it is the SHA-256 of the
    /// plaintext (see `encryption.rs`), so the skip fires whenever the remote
    /// digest matches.
    fn make_prepared_cse_for_skip(digest: &str) -> PreparedUpload {
        // The skip branch returns before any body is built, so the bytes are
        // never encrypted — but `CseParams` couples the cloud metadata with a
        // real encryptor, so build both from test material.
        let material = crate::file_manager::types::EncryptionMaterial {
            query_stage_master_key: SensitiveString::from(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                [0u8; 32],
            )),
            query_id: "qid".to_string(),
            smk_id: "1".to_string(),
        };
        let data = Bytes::from_static(b"would-be-ciphertext-bytes");
        let (encryptor, metadata) =
            super::super::encryption::build_encryptor(&material, data.len() as i64).unwrap();
        PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(data),
            digest: digest.to_string(),
            cse: Some(crate::file_manager::types::CseParams {
                metadata,
                encryptor,
            }),
        }
    }

    /// Mount a HEAD responder and a PUT responder with a usage
    /// expectation. Combined call form keeps each test focused on the
    /// behaviour it asserts.
    async fn mount_head_and_put(
        server: &MockServer,
        head_response: ResponseTemplate,
        expected_puts: u64,
    ) {
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(head_response)
            .mount(server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .expect(expected_puts)
            .mount(server)
            .await;
    }

    /// `MultipartParams` whose 1-byte threshold puts any non-empty body above
    /// the multipart threshold, at the resolved concurrency.
    fn always_multipart() -> MultipartParams {
        MultipartParams::from_server(Some(1), Some(4))
    }

    /// Every access-token upload is one streaming `PUT` of the whole object,
    /// including a body far above the multipart threshold: no session
    /// initiation `POST`, no `Content-Range`, and the digest metadata rides on
    /// that single request.
    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_upload_above_multipart_threshold_is_a_single_put() {
        const BODY_LEN: usize = 9 << 20;

        let server = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let digest = "0".repeat(64);
        let stage = make_stage_for_mock(&server.uri());
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from(vec![
                7u8;
                BODY_LEN
            ])),
            digest: digest.clone(),
            cse: None,
        };

        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a 9 MiB access-token upload should succeed as a single PUT");
        assert_eq!(status, UploadStatus::Uploaded);

        let received = server.received_requests().await.unwrap();
        assert!(
            received.iter().all(|r| r.method.as_str() != "POST"),
            "a single-PUT upload must not initiate a resumable session"
        );
        let puts: Vec<_> = received
            .iter()
            .filter(|r| r.method.as_str() == "PUT")
            .collect();
        assert_eq!(puts.len(), 1, "the whole body must go out in one PUT");

        let put = puts[0];
        assert_eq!(put.url.path(), "/my-bucket/prefix/file.csv");
        assert!(
            !put.headers.contains_key(reqwest::header::CONTENT_RANGE),
            "a whole-object PUT must not carry a Content-Range"
        );
        let expected_len = BODY_LEN.to_string();
        assert_eq!(
            put.headers
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(expected_len.as_str())
        );
        assert_eq!(
            put.headers
                .get(GCS_META_SFC_DIGEST)
                .and_then(|v| v.to_str().ok()),
            Some(digest.as_str())
        );
        assert_eq!(authorization(put), "Bearer fake-token");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_put_omits_content_encoding() {
        let server = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let digest = "0".repeat(64);
        let status = upload_to_gcs_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(Bytes::from_static(
                    b"hello world",
                )),
                digest: digest.clone(),
                cse: None,
            },
            &make_stage_for_mock(&server.uri()),
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(
                /* using_presigned_url */ false,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("bearer-token GCS PUT should succeed against the mock");
        assert_eq!(status, UploadStatus::Uploaded);

        let received = server.received_requests().await.unwrap();
        let put = received
            .iter()
            .find(|r| r.method.as_str() == "PUT")
            .expect("a PUT request should have been received");
        assert_eq!(
            put.headers
                .get(GCS_META_SFC_DIGEST)
                .and_then(|v| v.to_str().ok()),
            Some(digest.as_str()),
            "sfc-digest must still be present"
        );
        assert!(
            put.headers.get(reqwest::header::CONTENT_ENCODING).is_none(),
            "Content-Encoding must be absent on GCS PUT (got {:?})",
            put.headers.get(reqwest::header::CONTENT_ENCODING)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_upload_rejects_object_over_max_size() {
        let server = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let material = crate::file_manager::types::EncryptionMaterial {
            query_stage_master_key: SensitiveString::from(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                [0u8; 32],
            )),
            query_id: "qid".to_string(),
            smk_id: "1".to_string(),
        };
        let data = Bytes::from_static(b"tiny");
        let (encryptor, metadata) = super::super::encryption::build_encryptor(
            &material,
            (MultipartConfig::GCS.max_object + 1) as i64,
        )
        .unwrap();

        let error = upload_to_gcs_or_skip(
            PreparedUpload {
                source: crate::file_manager::types::PreparedSource::Bytes(data),
                digest: "0".repeat(64),
                cse: Some(crate::file_manager::types::CseParams {
                    metadata,
                    encryptor,
                }),
            },
            &make_stage_for_mock(&server.uri()),
            "huge.bin",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            always_multipart(),
            &test_policy(
                /* using_presigned_url */ false,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect_err("an object past the GCS 5 TiB ceiling must not start a PUT");
        assert!(
            matches!(error, GcsUploadError::FileTooLarge { .. }),
            "oversize GCS PUT must surface FileTooLarge, got: {error:?}"
        );
    }

    /// Above the threshold on the access-token path, the download HEADs for size
    /// then fetches via ranged GETs into a tempfile, reassembled byte-for-byte.
    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_ranged_download_reassembles_object() {
        use std::io::Read as _;

        let payload = b"hello ranged gcs object world".to_vec();
        let server = MockServer::builder().start().await;
        // HEAD reports the size via Content-Length (driven by the body length).
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; payload.len()]))
            .mount(&server)
            .await;
        // The single range returns the whole payload (206).
        let body = payload.clone();
        Mock::given(method("GET"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let spill = tempfile::tempdir().unwrap();
        let dl = download_from_gcs_streaming(
            &stage,
            "file.csv",
            /* per_file_presigned_url */ None,
            &test_policy(
                /* using_presigned_url */ false,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            /* per_file_index */ 0,
            always_multipart(),
            /* unsafe_file_write */ false,
            cloud_http::CloudSpillTarget::Temp {
                dir: spill.path(),
                cleanup: None,
            },
            TransferCtx::default(),
            &crate::governor::Governor::new().register_command(1),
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
        assert_eq!(got, payload, "reassembled object must match");
    }

    /// A non-encrypted ranged GCS download assembles straight into the caller's
    /// `.part` file, which the caller renames to the destination on success.
    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_ranged_download_assembles_into_part_file() {
        let payload = b"gcs ranged straight into dot part".to_vec();
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; payload.len()]))
            .mount(&server)
            .await;
        let body = payload.clone();
        Mock::given(method("GET"))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(206).set_body_bytes(body.clone())
            })
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let dl = download_from_gcs_streaming(
            &stage,
            "file.csv",
            /* per_file_presigned_url */ None,
            &test_policy(
                /* using_presigned_url */ false,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            /* per_file_index */ 0,
            always_multipart(),
            /* unsafe_file_write */ false,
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

    /// A failed ranged GCS download drains its in-flight writes and removes the
    /// `.part`, so a failure never leaves a partial file behind.
    #[tokio::test(flavor = "multi_thread")]
    async fn gcs_ranged_download_failure_removes_part_file() {
        let server = MockServer::builder().start().await;
        // HEAD advertises 32 bytes, but every ranged GET returns a 4-byte body,
        // tripping the range-length guard and failing the download.
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 32]))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![0u8; 4]))
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let dir = tempfile::tempdir().unwrap();
        let part_path = dir.path().join("out.dat.part");
        let result = download_from_gcs_streaming(
            &stage,
            "file.csv",
            /* per_file_presigned_url */ None,
            &test_policy(
                /* using_presigned_url */ false,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            /* per_file_index */ 0,
            always_multipart(),
            /* unsafe_file_write */ false,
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

    #[tokio::test]
    async fn upload_to_gcs_or_skip_skips_when_digest_matches_under_overwrite_true() {
        // With the opt-in flag set, the content-match skip fires under
        // `overwrite=true`: the remote digest equals the local one, so the
        // redundant upload is skipped (`storage_client.py:214-220` parity,
        // now gated by `skip_upload_on_content_match`).
        let server = MockServer::builder().start().await;
        let digest = "ZGlnZXN0Lw==";
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, digest),
            /* expected_puts */ 0,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest(digest);
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_skips_when_digest_matches_under_overwrite_false() {
        // Edge: when both the existence skip and the digest skip would
        // fire, the existence skip short-circuits first (cheaper, no
        // header parsing). Either way the outcome is `Skipped` and no
        // PUT is issued — `expect(0)` guards both.
        let server = MockServer::builder().start().await;
        let digest = "ZGlnZXN0Lw==";
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, digest),
            /* expected_puts */ 0,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest(digest);
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_uploads_when_digest_mismatches_under_overwrite_true() {
        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, "remote-digest-differs"),
            /* expected_puts */ 1,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest("local-digest-value");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_uploads_when_remote_digest_missing_under_overwrite_true() {
        // Python parity for older objects without the `sfc-digest`
        // header: `meta.sha256_digest == file_header.digest` evaluates
        // to `Some(_) == None == false`, so the skip does not fire and
        // the upload proceeds.
        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200),
            /* expected_puts */ 1,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest("local-digest-value");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_skips_existence_when_overwrite_false_and_remote_digest_missing()
    {
        // A remote object without a digest header must still trigger the
        // existence-skip when `overwrite=false`. Locks in that the digest
        // branch does not displace the existence branch.
        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200),
            /* expected_puts */ 0,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest("local-digest-value");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_uploads_on_404_under_overwrite_false() {
        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(404),
            /* expected_puts */ 1,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest("local-digest-value");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
    }

    /// A 412 is terminal even when caller configuration marks it retryable.
    /// The overwrite request remains unconditional and surfaces the response.
    #[tokio::test]
    async fn overwrite_single_put_does_not_retry_412() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(404))
            .expect(/* expected_request_count */ 0)
            .mount(&server)
            .await;

        let attempts = Arc::new(AtomicU64::new(0));
        let attempts_for_response = Arc::clone(&attempts);
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(move |_request: &Request| {
                attempts_for_response.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                ResponseTemplate::new(412).set_body_string("terminal precondition failure")
            })
            .expect(/* expected_request_count */ 1)
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let policy = policy_with_retryable_412(/* using_presigned_url */ false);
        let error = upload_to_gcs_or_skip(
            prepared_upload_with_digest("local-digest"),
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &policy,
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect_err("an unconditional 412 should surface without retry");

        assert!(matches!(
            error,
            GcsUploadError::GcsHttp {
                status_code: 412,
                ..
            }
        ));
        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the overwrite PUT must not retry a terminal 412"
        );
        let requests = server
            .received_requests()
            .await
            .expect("wiremock should retain received requests");
        assert!(
            requests
                .iter()
                .filter(|request| request.method.as_str() == "PUT")
                .all(|request| !request.headers.contains_key(GCS_IF_GENERATION_MATCH)),
            "overwrite PUTs must remain unconditional"
        );
    }

    /// HEAD remains a bandwidth optimization. The XML generation precondition
    /// closes the race when another writer creates the object after the 404.
    #[tokio::test]
    async fn conditional_single_put_maps_toctou_412_to_skipped() {
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .and(header("x-goog-if-generation-match", "0"))
            .respond_with(ResponseTemplate::new(412).set_body_string("precondition failed"))
            .expect(1)
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let policy = policy_with_retryable_412(/* using_presigned_url */ false);
        let status = upload_to_gcs_or_skip(
            prepared_upload_with_digest("local-digest"),
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &policy,
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("a failed conditional XML PUT is a normal skip");

        assert_eq!(status, UploadStatus::Skipped);
    }

    /// A presigned request that does not authorize all required upload headers
    /// cannot satisfy OVERWRITE=FALSE, so a missing object errors before PUT.
    /// The HEAD optimization still runs first so an existing object can skip.
    #[tokio::test]
    async fn presigned_put_without_signed_generation_header_fails_closed() {
        let server = MockServer::builder().start().await;
        let object_url = format!("{}/signed-object", server.uri());
        Mock::given(method("HEAD"))
            .and(path("/signed-object"))
            .respond_with(ResponseTemplate::new(404))
            .expect(/* expected_request_count */ 1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/signed-object"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let mut stage = make_stage_for_mock(&server.uri());
        stage.presigned_url = Some(object_url);
        let result = upload_to_gcs_or_skip(
            prepared_upload_with_digest("local-digest"),
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(
                /* using_presigned_url */ true,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(GcsUploadError::ConditionalCreateUnsupported { .. })
            ),
            "unsigned presigned conditional create must fail closed, got {result:?}"
        );
        server.verify().await;
    }

    #[tokio::test]
    async fn presigned_put_without_required_headers_still_skips_existing_object() {
        let server = MockServer::builder().start().await;
        let object_url = format!("{}/signed-object", server.uri());
        Mock::given(method("HEAD"))
            .and(path("/signed-object"))
            .respond_with(ResponseTemplate::new(200))
            .expect(/* expected_request_count */ 1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/signed-object"))
            .respond_with(ResponseTemplate::new(200))
            .expect(/* expected_request_count */ 0)
            .mount(&server)
            .await;

        let mut stage = make_stage_for_mock(&server.uri());
        stage.presigned_url = Some(object_url);
        let status = upload_to_gcs_or_skip(
            prepared_upload_with_digest("local-digest"),
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(
                /* using_presigned_url */ true,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("an existing object should skip before signed-header validation");

        assert_eq!(status, UploadStatus::Skipped);
    }

    fn upload_headers_for_signature_test(uses_cse: bool) -> GcsUploadHeaders<'static> {
        GcsUploadHeaders {
            conditional_create: true,
            digest: "digest",
            cse: uses_cse.then_some(GcsCseUploadMetadata {
                encryption_data: "encryption-data",
                material_description: "material-description",
            }),
        }
    }

    #[test]
    fn presigned_upload_header_contract_covers_sse_and_cse_metadata() {
        let generation_only =
            "https://example.test/object?X-Goog-SignedHeaders=host%3Bx-goog-if-generation-match";
        assert!(
            !presigned_url_signs_required_upload_headers(
                generation_only,
                upload_headers_for_signature_test(/* uses_cse */ false),
            ),
            "the always-emitted digest header must also be signed"
        );

        let sse = "https://example.test/object?X-Goog-SignedHeaders=host%3B\
                   x-goog-if-generation-match%3Bx-goog-meta-sfc-digest";
        assert!(presigned_url_signs_required_upload_headers(
            sse,
            upload_headers_for_signature_test(/* uses_cse */ false),
        ));
        assert!(
            !presigned_url_signs_required_upload_headers(
                sse,
                upload_headers_for_signature_test(/* uses_cse */ true),
            ),
            "CSE uploads must also sign both encryption metadata headers"
        );

        let cse = "https://example.test/object?X-Goog-SignedHeaders=host%3B\
                   x-goog-if-generation-match%3Bx-goog-meta-encryptiondata%3B\
                   x-goog-meta-matdesc%3Bx-goog-meta-sfc-digest";
        assert!(presigned_url_signs_required_upload_headers(
            cse,
            upload_headers_for_signature_test(/* uses_cse */ true),
        ));
    }

    /// A presigned URL whose `X-Goog-SignedHeaders` covers every emitted
    /// `x-goog-*` header gets the same conditional-create semantics as the
    /// token path. No URL GS mints today has that shape.
    #[tokio::test]
    async fn presigned_put_with_all_signed_sse_headers_is_conditional() {
        let server = MockServer::builder().start().await;
        let object_url = format!(
            "{}/signed-object?X-Goog-SignedHeaders=host%3B\
             x-goog-if-generation-match%3Bx-goog-meta-sfc-digest",
            server.uri()
        );
        Mock::given(method("HEAD"))
            .and(path("/signed-object"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/signed-object"))
            .and(header("x-goog-if-generation-match", "0"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let mut stage = make_stage_for_mock(&server.uri());
        stage.presigned_url = Some(object_url);
        let status = upload_to_gcs_or_skip(
            prepared_upload_with_digest("local-digest"),
            &stage,
            "file.csv",
            /* overwrite */ false,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(
                /* using_presigned_url */ true,
                DEFAULT_PUT_GET_MAX_ATTEMPTS,
            ),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .expect("signed conditional-create header should permit the upload");

        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_digest_skip_fires_for_cse_when_digests_match() {
        // CSE digest now hashes the plaintext (see `encryption.rs`), so it
        // is stable across uploads and cross-driver interoperable. When the
        // remote `sfc-digest` matches the local plaintext digest, the skip
        // fires even for a CSE object under `OVERWRITE=TRUE` — no PUT.
        let server = MockServer::builder().start().await;
        let digest = "plaintext-sha256";
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, digest),
            /* expected_puts */ 0,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = make_prepared_cse_for_skip(digest);
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_uploads_for_cse_when_digests_differ() {
        // Different remote content => the plaintext digests differ, so the
        // skip does not fire and the CSE object is re-uploaded.
        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200)
                .insert_header(GCS_META_SFC_DIGEST, "remote-plaintext-sha256"),
            /* expected_puts */ 1,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = make_prepared_cse_for_skip("local-plaintext-sha256");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_skip_on_empty_file_digest_match() {
        // SHA-256 of the empty byte string in Base64 — the well-known
        // `47DEQpj…` value. The skip branch must treat the empty-file
        // case like any other; both ends produce the same digest, so
        // the skip fires.
        const EMPTY_SHA256_B64: &str = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";

        let server = MockServer::builder().start().await;
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, EMPTY_SHA256_B64),
            /* expected_puts */ 0,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = PreparedUpload {
            source: crate::file_manager::types::PreparedSource::Bytes(Bytes::new()),
            digest: EMPTY_SHA256_B64.to_string(),
            cse: None,
        };
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ true,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Skipped);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_uploads_when_digest_matches_but_opt_in_off() {
        // The core SNOW-3715266 regression: `overwrite=true` with the flag
        // OFF makes `head_needed` false, so the content-match skip is elided
        // and the file is re-uploaded. GCS previously skipped here
        // unconditionally, diverging from legacy Python; this pins the
        // restored opt-in parity.
        //
        // Because the HEAD is elided, the matching digest mounted below is
        // never fetched or compared under these args — the test would pass
        // the same with a mismatching or absent one. It stays as a guard:
        // were the code to regress to the old *unconditional* content-match
        // skip, that matching digest would make it skip and this `Uploaded`
        // assertion would fail.
        let server = MockServer::builder().start().await;
        let digest = "ZGlnZXN0Lw==";
        mount_head_and_put(
            &server,
            ResponseTemplate::new(200).insert_header(GCS_META_SFC_DIGEST, digest),
            /* expected_puts */ 1,
        )
        .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest(digest);
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
    }

    #[tokio::test]
    async fn upload_to_gcs_or_skip_issues_no_head_when_overwrite_true_and_opt_in_off() {
        // `overwrite=true` + flag OFF => neither skip branch can fire, so the
        // HEAD probe is elided entirely (mirrors Azure/S3). Assert zero HEAD
        // requests and exactly one PUT.
        let server = MockServer::builder().start().await;
        Mock::given(method("HEAD"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/my-bucket/prefix/file.csv"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let stage = make_stage_for_mock(&server.uri());
        let prepared = prepared_upload_with_digest("local-digest-value");
        let status = upload_to_gcs_or_skip(
            prepared,
            &stage,
            "file.csv",
            /* overwrite */ true,
            /* skip_upload_on_content_match */ false,
            MultipartParams::default(),
            &test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS),
            TransferCtx::default(),
            &TransferOp::isolated_for_tests(),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Uploaded);
        let requests = server
            .received_requests()
            .await
            .expect("wiremock should retain received requests");
        let put = requests
            .iter()
            .find(|request| request.method.as_str() == "PUT")
            .expect("the upload should issue one PUT");
        assert!(
            !put.headers.contains_key("x-goog-if-generation-match"),
            "overwrite=true must not attach a generation precondition"
        );
    }

    /// Two command-scoped operations sharing a cap of 1 must not have overlapping
    /// whole-object GCS PUTs. This is the end-to-end leaf proof that
    /// `upload_to_gcs` admits through `gcs_upload_with_retry`.
    ///
    /// Coordination is async (`Notify` + governor queue) so a single-worker
    /// runtime cannot false-pass by stalling the second task in a blocking
    /// mock handler.
    #[tokio::test(flavor = "current_thread")]
    async fn two_operations_respect_shared_in_flight_cap() {
        use crate::governor::Governor;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        use tokio::sync::Notify;

        let server = MockServer::builder().start().await;
        let first_entered = Arc::new(Notify::new());
        let first_seen = Arc::new(AtomicBool::new(false));
        Mock::given(method("PUT"))
            .respond_with({
                let first_entered = first_entered.clone();
                let first_seen = first_seen.clone();
                move |_req: &Request| {
                    if !first_seen.swap(true, Ordering::SeqCst) {
                        first_entered.notify_one();
                        // Async hold on wiremock's server — does not block the
                        // test worker. Released when the delay elapses after
                        // the second operation is observed queued.
                        ResponseTemplate::new(200).set_delay(Duration::from_millis(150))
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
        let stage = make_stage_for_mock(&server.uri());
        let policy = test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let upload_a = tokio::spawn({
            let stage = stage.clone();
            let policy = policy.clone();
            async move {
                upload_to_gcs_or_skip(
                    prepared_upload_with_digest("cap-a"),
                    &stage,
                    "a.csv",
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
                upload_to_gcs_or_skip(
                    prepared_upload_with_digest("cap-b"),
                    &stage,
                    "b.csv",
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
        let wait_start = tokio::time::Instant::now();
        while governor.queued() != 1 {
            assert!(
                wait_start.elapsed() < Duration::from_secs(2),
                "second operation must queue before the first mock delay elapses"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(
            governor.in_flight(),
            1,
            "second operation must stay queued until the first attempt is released"
        );

        upload_a.await.expect("join A").expect("operation A upload");
        upload_b.await.expect("join B").expect("operation B upload");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    /// Cap-1 concurrent ranged GET: the second range stays queued until the
    /// first range body is fully consumed.
    #[tokio::test(flavor = "current_thread")]
    async fn gcs_ranged_get_respects_shared_in_flight_cap() {
        let (endpoint, first_headers, release_first_body) = start_stalled_206_range_server().await;
        let url = format!("{endpoint}/my-bucket/prefix/file.csv");

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let op_a = governor.register_command(32);
        let op_b = governor.register_command(32);
        let stage = make_stage_for_mock(&endpoint);
        let client = create_gcs_client(&stage, None).await.expect("GCS client");
        let range = multipart::DownloadRange { start: 0, end: 3 };
        let policy = test_policy(false, DEFAULT_PUT_GET_MAX_ATTEMPTS);

        let get_a = tokio::spawn({
            let client = client.clone();
            let url = url.clone();
            let policy = policy.clone();
            async move { gcs_get_range(&client, &url, "fake-token", &range, &policy, &op_a).await }
        });
        notified_soon(&first_headers).await;
        assert_eq!(governor.in_flight(), 1);

        let get_b = tokio::spawn({
            let client = client.clone();
            let url = url.clone();
            let policy = policy.clone();
            async move { gcs_get_range(&client, &url, "fake-token", &range, &policy, &op_b).await }
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        release_first_body.notify_one();
        get_a.await.expect("join A").expect("range A");
        get_b.await.expect("join B").expect("range B");
        assert_eq!(governor.in_flight(), 0);
        assert_eq!(governor.queued(), 0);
    }

    #[test]
    fn gcs_upload_retry_maps_deadline_and_admission_to_dedicated_variants() {
        use crate::governor::AcquireError;
        let elapsed = Duration::from_millis(12);
        let budget = Duration::from_millis(10);
        assert!(matches!(
            GcsUploadRetry.on_deadline_exceeded(elapsed, budget),
            GcsRequestError::DeadlineExceeded {
                elapsed: e,
                budget: b,
            } if e == elapsed && b == budget
        ));
        assert!(matches!(
            GcsRequestError::from(AcquireWaitError::Acquire(AcquireError)),
            GcsRequestError::Admission { .. }
        ));
        assert!(matches!(
            GcsUploadError::from(GcsRequestError::DeadlineExceeded { elapsed, budget }),
            GcsUploadError::DeadlineExceeded { .. }
        ));
        assert!(matches!(
            GcsUploadError::from(GcsRequestError::Admission {
                source: AcquireError,
            }),
            GcsUploadError::Admission { .. }
        ));
        assert!(matches!(
            GcsUploadError::from(AcquireWaitError::Acquire(AcquireError)),
            GcsUploadError::Admission { .. }
        ));
        assert!(matches!(
            GcsDownloadError::from(AcquireWaitError::DeadlineExceeded { elapsed, budget }),
            GcsDownloadError::DeadlineExceeded { .. }
        ));
    }

    #[test]
    fn shared_http_deadline_stays_a_gcs_deadline() {
        let configured = Duration::from_millis(20);
        let elapsed = Duration::from_millis(21);
        let mapped = map_http_error(HttpError::DeadlineExceeded {
            configured,
            elapsed,
            attempts: 2,
            last_status: crate::http::retry::LastStatus::Transport,
            location: Location::default(),
        });

        assert!(matches!(
            mapped,
            GcsRequestError::DeadlineExceeded {
                elapsed: actual_elapsed,
                budget,
            } if actual_elapsed == elapsed && budget == configured
        ));
    }

    #[tokio::test]
    async fn gcs_whole_object_put_deadline_is_dedicated_variant() {
        use crate::governor::{Governor, RequestKind};

        let server = MockServer::builder().start().await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let holder = governor.register_command(32);
        let blocked = governor.register_command(32);
        let _hold = holder.acquire(RequestKind::WholeObjectPut).await.unwrap();

        let mut policy = test_policy(false, 2);
        policy.max_elapsed = Some(Duration::from_millis(40));
        let result = upload_to_gcs_or_skip(
            prepared_upload_with_digest("deadline"),
            &make_stage_for_mock(&server.uri()),
            "deadline.csv",
            true,
            false,
            MultipartParams::default(),
            &policy,
            TransferCtx::default(),
            &blocked,
        )
        .await;
        assert!(
            matches!(result, Err(GcsUploadError::DeadlineExceeded { .. })),
            "expected DeadlineExceeded, got {result:?}"
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "no outbound PUT when admission waits past max_elapsed"
        );
    }

    #[tokio::test]
    async fn gcs_streaming_get_holds_permit_until_body_eof() {
        let body_stalled = Arc::new(Notify::new());
        let release_body = Arc::new(Notify::new());
        let url = start_stalled_body_server(body_stalled.clone(), release_body.clone()).await;
        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let get_op = governor.register_command(32);
        let waiter_op = governor.register_command(32);
        let stage = make_stage_info(StageInfoOverrides {
            presigned_url: Some(url),
            creds: Some(CloudCredentials::Gcs {
                gcs_access_token: None,
            }),
            ..Default::default()
        });

        let download = gcs_get_streaming(
            &stage,
            "object",
            None,
            &test_policy(true, 1),
            0,
            TransferCtx::default(),
            &get_op,
        )
        .await
        .expect("open admitted GET");
        body_stalled.notified().await;

        let waiter = tokio::spawn(async move {
            waiter_op
                .acquire(RequestKind::WholeObjectGet)
                .await
                .expect("waiter permit")
        });
        wait_until(|| governor.queued() == 1).await;
        assert_eq!(governor.in_flight(), 1);

        release_body.notify_one();
        let reader = download.body.into_reader().expect("stream reader");
        tokio::task::spawn_blocking(move || {
            let mut reader = reader;
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).expect("drain body");
            bytes
        })
        .await
        .expect("join body drain");
        let waiter_permit = waiter.await.expect("join waiter");
        drop(waiter_permit);
        assert_eq!(governor.in_flight(), 0);
    }

    #[tokio::test]
    async fn aborting_gcs_streaming_get_releases_permit() {
        let body_stalled = Arc::new(Notify::new());
        let release_body = Arc::new(Notify::new());
        let url = start_stalled_body_server(body_stalled.clone(), release_body.clone()).await;
        let governor = Governor::try_with_capacity(1).expect("test capacity");
        let get_op = governor.register_command(32);
        let waiter_op = governor.register_command(32);
        let stage = make_stage_info(StageInfoOverrides {
            presigned_url: Some(url),
            creds: Some(CloudCredentials::Gcs {
                gcs_access_token: None,
            }),
            ..Default::default()
        });

        let download = gcs_get_streaming(
            &stage,
            "object",
            None,
            &test_policy(true, 1),
            0,
            TransferCtx::default(),
            &get_op,
        )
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

    #[tokio::test]
    async fn gcs_head_and_put_share_one_permit() {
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
        let stage = make_stage_for_mock(&format!("http://{address}"));
        let upload = tokio::spawn(async move {
            upload_to_gcs_or_skip(
                prepared_upload_with_digest("head-put"),
                &stage,
                "file.csv",
                false,
                false,
                MultipartParams::default(),
                &test_policy(false, 1),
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
    async fn gcs_head_and_get_share_one_permit() {
        use crate::governor::{Governor, RequestKind};

        const PAYLOAD: &[u8] = b"hello gcs";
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
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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
        let stage = make_stage_for_mock(&format!("http://{address}"));
        let download = tokio::spawn(async move {
            let dl = download_from_gcs_streaming(
                &stage,
                "file.csv",
                None,
                &test_policy(false, 1),
                0,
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
}
