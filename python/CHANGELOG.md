# Changelog

## Upcoming Release

In-progress notes are files under `changelog/unreleased/`.

## 5.4.0 (December 11, 2026)

New features:

- Added `serialize` and `serialized_types` to `ArrowConverterContext` so a `converter_class` can convert bind parameters before they are sent. (snowflakedb/drivers#4052)

Changes:

- Changed a login that runs past its browser-flow budget to report `authentication_timeout` as the parameter its error names, instead of no parameter. (snowflakedb/drivers#3912)
- Changed the legacy network_timeout to map to query_timeout and
  request_timeout for integers and numeric strings. Set query_timeout for
  a hard limit on query execution.
  ConnectionConfig backoff fields and retry_max_attempts now default to None so the core
  chooses defaults for each operation. (snowflakedb/drivers#3964)
- Changed execute(timeout=…) to enforce a client deadline with 60 seconds
  of grace, bounded by query_timeout. Polls of an accepted query keep
  retrying through outages until query_timeout, a statement timeout, or
  cancellation. (snowflakedb/drivers#3964)
- Changed statement submission, including `execute_async()`, and login to retry without a 300-second window by default, as the legacy connector does: unless `retry_max_attempts` is set, retries continue until they succeed or `query_timeout`, the `execute()` timeout, `login_timeout`, or cancellation stops them. (snowflakedb/drivers#4108)
- Changed query submission and result polling to retry interrupted response bodies and retry after 60 seconds without headers or body data. (snowflakedb/drivers#4099)
- Changed query submission and result polling to allow active responses to continue past 300 seconds when no per-attempt timeout is set. (snowflakedb/drivers#4099)

Bug fixes:

- Fixed empty results so `fetch_pandas_all()`, `fetch_arrow_all()` and `ResultBatch.to_pandas()`/`to_arrow()` return the column types of the previous major version (naive `datetime64[ns]` timestamps, `date64`, `time64[ns]`, `int64` intervals), `get_result_batches()` returns one batch, and `create_iter()` yields no table for an empty batch. (snowflakedb/drivers#3872)
- Fixed the background refresh of cached certificate revocation lists (CRLs) stopping after its first scheduled refresh with an "invalid key" panic, which left cached CRLs to expire; background refresh now restarts when the driver next sets up a new HTTPS client with CRL checking enabled. (snowflakedb/drivers#3496)
- Improved retry recovery when an HTTP/2 connection silently stops responding. (snowflakedb/drivers#4094)
- Fixed legacy connection options overriding explicit settings supplied
  with uppercase or mixed-case names. Legacy option names are also matched
  case-insensitively, including when one legacy option sets two newer
  options. (snowflakedb/drivers#4003)
- Fixed a master-token error (GS 390113/390114/390115) returned while renewing the session raising `DatabaseError` instead of `ReauthenticationRequest`. (snowflakedb/drivers#3815)
- Fixed snowflake-core (Snowflake Python API) failing every request on a connection after its session token expired, by adding the missing `connection.rest._renew_session()`; requests that hit the expiry at the same time share one renewal. (snowflakedb/drivers#3815)
- Fixed `get_results_from_sfqid()` and `query_result()` failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)
- Fixed `socket_timeout` to set and report only the connection timeout. (snowflakedb/drivers#4093)

Internal changes:

- Changed telemetry to report only connector class names for subclasses of `Connection` and cursor classes. (snowflakedb/drivers#4053)

## 5.3.0 (December 3, 2026)

New features:

- Added the `enable_dpop_bound_session` connection option, which, on accounts where the server supports DPoP-bound sessions, binds key-pair and workload identity sessions to a key generated at login so that a copied session token cannot be used without that key. (snowflakedb/drivers#3357)
- Added the `SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS` environment variable, which sets the per-probe platform-detection timeout in milliseconds. (snowflakedb/drivers#3034)
- Added the `converter_class` connection parameter, which takes an `ArrowConverterContext` subclass whose `deserialize` method converts fetched values. (snowflakedb/drivers#3290)
- Added the type-code constants (`FIXED`, `TEXT`, `VARIANT`, and the rest) and `FIELD_NAME_TO_ID`, the inverse of `FIELD_ID_TO_NAME`, to `snowflake.connector.constants`, so `converter_class` implementations can build `deserialized_types` and compare `column.type_code` without importing private modules. (snowflakedb/drivers#3857)
- Added `client_tls_post_quantum_hello_retry` telemetry and a once-per-process `INFO` log when the server forces a post-quantum TLS HelloRetryRequest, along with `prefer_post_quantum` and `post_quantum_hello_retry` fields on `client_tcp_retransmits` and an updated retransmit warning when retransmits also occur. (snowflakedb/drivers#3625)
- Added native IPADDRESS support: results are returned as `ipaddress.IPv4Address` / `IPv6Address`, `cursor.description` reports the `IPADDRESS` type code, and IP address objects can be bound as parameters. (snowflakedb/drivers#2907)
- JSON and schema-only results with an `ipaddress` rowtype no longer fail with "Unsupported column type". The column maps to a Utf8 Arrow field with `logicalType` `IPADDRESS`, the same shape as Arrow results. (snowflakedb/drivers#2907)
- Added the `open_external_browser_callback` connection parameter, which receives the `EXTERNALBROWSER` or OAuth authorization code login URL instead of the driver opening the system browser. (snowflakedb/drivers#3065)
- Added a public `statement_parameters` argument on `execute` and `execute_async` for per-query parameters such as `CLIENT_RESULT_CHUNK_SIZE`, with `_statement_params` still working and warning to use `statement_parameters`. (snowflakedb/drivers#3094)
- Added `Connection.get_query_status_info` (sync and async) returning a `QueryStatusInfo` object with server-reported timings, warehouse details, and error fields, while `get_query_status` continues to return the `QueryStatus` enum. (snowflakedb/drivers#3377)
- Added `snowflake.connector.token_cache.set_token_cache_backend()`, which stores cached SSO, MFA, and OAuth tokens through a keyring-style backend, such as one passed to `keyring.set_keyring()` in 4.x, on every OS. (snowflakedb/drivers#3291)
- Added a warning, and a `client_tcp_retransmits` telemetry event, when the TCP connections opened for the first login in a process on Linux or macOS retransmitted data, which points to packet loss on the network path. (snowflakedb/drivers#3593)
- Added support for GET with `PATTERN` inside Python stored procedures. (snowflakedb/drivers#3570)
- Added support for downloading files from stages inside Python stored procedures through `session.file.get` and `session.file.get_stream`, reading the bytes through the host instead of cloud storage. (snowflakedb/drivers#3411)
- Added support for uploading files to stages inside Python stored procedures through `session.file.put`, `session.file.put_stream`, and `cursor.upload_stream`, sending the bytes through the host instead of cloud storage. (snowflakedb/drivers#3410)
- Added support for result sets with remote chunks inside XP stored procedures, fetching the chunks through the host instead of cloud storage. (snowflakedb/drivers#3409)
- Added support for large array binds inside Python stored procedures, uploading the bind data through the host instead of a `PUT`. (snowflakedb/drivers#3570)

Changes:

- Improved fetch performance for `NUMBER` columns with a scale and for DECFLOAT columns when `use_core_arrow` is enabled. (snowflakedb/drivers#3787)
- Changed `cursor.execute()` to warn about unknown public keyword arguments instead of raising `TypeError`. (snowflakedb/drivers#3286)
- Improved `fetchone` and row iteration latency. (snowflakedb/drivers#3351)
- Improved fetch latency for small results when `use_core_arrow` is enabled. (snowflakedb/drivers#3178)
- Improved key-pair login errors to say why the private key could not be loaded, for example that the passphrase is wrong, instead of only "Authentication failed". (snowflakedb/drivers#3404)
- Changed the native core to log each HTTP request, response and HTTP retry at DEBUG instead of INFO or WARN. (snowflakedb/drivers#3618)
- Improved download throughput for large results by starting the next chunk download as soon as any download finishes. (snowflakedb/drivers#3473)
- Improved multi-file PUT and GET throughput by starting the next file as soon as any transfer finishes, instead of waiting for the oldest one. (snowflakedb/drivers#3205)
- Improved driver performance by building the native library optimized for speed, at the cost of a larger package size. (snowflakedb/drivers#3175)
- Changed a new connection to reuse the driver's most recent REST HTTP client, and its idle sockets, when the TLS, proxy, and connect-timeout settings are unchanged, which makes reconnecting within 30 seconds faster; setting `SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE` to `true` or `1` builds a new client for every connection. A macOS or Windows system proxy change applies once a connection's settings differ from the cached client's or the process restarts. (snowflakedb/drivers#3644)
- Improved `fetch_arrow_all` and `fetch_pandas_all` latency for small results when `use_core_arrow` is enabled. (snowflakedb/drivers#3368)
- Changed GCS PUT/GET to use the `endPoint` and `useVirtualUrl` the server returns in stage info when present, and declared the `GCS_ENDPOINT_IN_STAGE_LOCATIONINFO` login capability so the server can send them. (snowflakedb/drivers#3454)
- Changed the TLS handshake to send a classical key share first so the ClientHello fits in one packet, with the new `tls_prefer_post_quantum` connection parameter restoring the post-quantum-first order. (snowflakedb/drivers#3366)
- Changed the connection diagnostic's TLS check to honor `min_tls_version` and `max_tls_version` when `tls_skip_verify` is set. (snowflakedb/drivers#3366)

Bug fixes:

- Fixed native Arrow text fetches so a value that is not valid UTF-8 raises InterfaceError instead of aborting the iterator. (snowflakedb/drivers#3241)
- Fixed result chunk downloads failing on the first interrupted response body when `chunk_download_read_timeout` is disabled or unset; the download is now retried up to `retry_max_attempts` total attempts. (snowflakedb/drivers#3739)
- Fixed result chunk download errors omitting the underlying network cause, such as a TLS, connection, or truncated-response failure. (snowflakedb/drivers#3739)
- Fixed result set fetches hanging indefinitely when a chunk download stalls; downloads now time out after 30 seconds without data and are retried, configurable with `chunk_download_read_timeout`. (snowflakedb/drivers#3515)
- Fixed result chunk download retries ignoring `retry_max_attempts` and `retry_backoff_*` connection settings. (snowflakedb/drivers#3514)
- Fixed an issue where HTTP requests retried up to 5 times after a TLS handshake or CRL certificate revocation failure instead of failing immediately. (snowflakedb/drivers#3499)
- Fixed `Cursor.download_stream` returning a different stage file whose name starts with the requested name; a request that matches more than one stage file now raises `OperationalError`. (snowflakedb/drivers#3714)
- Fixed `ProgrammingError.query` being `None` for errors from `execute` and `describe`; it now holds the SQL that was sent, as in the old driver. (snowflakedb/drivers#3571)
- Fixed `cursor.execute(timeout=...)` being ignored; the query now runs with that statement timeout. (snowflakedb/drivers#3286)
- Fixed a panic on macOS when the system configuration store is unavailable during proxy detection. (snowflakedb/drivers#3860)
- Fixed Azure workload identity authentication on Azure ML by requesting the token from `MSI_ENDPOINT` with the protocol Azure ML expects, using `DEFAULT_IDENTITY_CLIENT_ID` when no managed identity client ID is set, and falling back to IMDS when `MSI_ENDPOINT` or `MSI_SECRET` is empty. (snowflakedb/drivers#3248)
- Fixed Azure workload identity login ignoring `AZURE_CLIENT_ID` when selecting the managed identity. `MANAGED_IDENTITY_CLIENT_ID` still takes precedence. (snowflakedb/drivers#3248)
- Fixed `ADVISORY` certificate revocation checking (`crl_check_mode=ADVISORY`) so that CRL download, verification, and missing-distribution-point errors log a warning and allow the connection instead of failing with `CRL validation failed: chain revoked`. (snowflakedb/drivers#3566)
- Fixed `ADVISORY` certificate revocation checking so that when the server presents several candidate certificate chains, a revoked chain combined with a chain whose CRL check could not be completed allows the connection instead of failing. (snowflakedb/drivers#3566)
- Fixed a possible crash when the application changes environment variables while the CRL background threads look up the default CRL cache directory; the directory is now chosen once, when the driver is initialized. (snowflakedb/drivers#3491)
- Fixed the CRL background refresher stopping when a cached CRL was valid for more than about four years; background refreshes are now between one minute and one day apart. (snowflakedb/drivers#3495)
- Fixed the driver repeatedly re-downloading a CRL that had not changed since its last download. (snowflakedb/drivers#3495)
- Fixed GET from a stage without client-side encryption, such as an external S3 stage, failing with `data did not match any variant of untagged enum OneOrMany`. (snowflakedb/drivers#3226)
- Fixed OAuth authorization-code login so a supplied client id is kept when no client secret is set, and the token request sends that client id without HTTP Basic authentication. When the client id is unset and Snowflake is the identity provider, the default local application client is still used. (snowflakedb/drivers#2876)
- Fixed OAuth login to retry temporary identity provider token endpoint failures: client-credentials and authorization-code requests retry timeouts, dropped connections, and HTTP 408, 429, and 5xx, while refresh-token requests, whose tokens may rotate, retry only failed connection attempts and HTTP 429 and 503, all within the authentication timeout. (snowflakedb/drivers#2878)
- Fixed OAuth authorization-code login to keep the cached refresh token when the refresh request fails for a temporary reason, and to leave half of the remaining authentication timeout for the browser login when the refresh stalls. (snowflakedb/drivers#2878)
- Changed OAuth authorization-code login to report that the first token request may have used the code when its retry is rejected with `invalid_grant`, instead of showing only `invalid_grant`. (snowflakedb/drivers#2878)
- Fixed a crash on Python 3.14 process exit when background driver log events arrive during interpreter shutdown. (snowflakedb/drivers#3830)
- Fixed an issue where `send_http` accepted relative paths that resolve to a different host than the connection's server; such paths are now rejected. (snowflakedb/drivers#3501)
- Fixed a synchronous query that is still running at its second or later session-token expiry failing with `390112 Session expired - reauthentication required`; the driver now refreshes the session at every expiry while it waits for the result. (snowflakedb/drivers#3315)
- Fixed a session-token expiry while waiting on an async-execution-mode query or a metadata (`SHOW`) query re-sending the statement; the driver now retries only the request that hit the expiry and keeps waiting on the same query. (snowflakedb/drivers#3315)
- Fixed the connection diagnostic warning for an invalid `connection_diag_allowlist_path`, which claimed the driver would fetch the allowlist from Snowflake; it now says only the account host is probed and how to supply the allowlist file. The report no longer says the driver could not connect to Snowflake to get the allowlist. (snowflakedb/drivers#3140)
- Fixed `connect()` hanging in a process forked after the connector was used; the child now raises `ProgrammingError` that says fork() has to happen before the connector is first used. (snowflakedb/drivers#3650)
- Fixed queries and result fetches blocking every request in a gunicorn gevent worker; set `SNOWFLAKE_GEVENT_THREADPOOL_SIZE` (default 32) to at least the number of concurrent Snowflake calls per worker. (snowflakedb/drivers#3535)
- Fixed `Ctrl-C` and exceptions raised by signal handlers (for example a `SIGALRM` timeout or Celery's soft time limit) being ignored while `cursor.execute()` waits for a query; the exception is now raised promptly and the running query is aborted on the server. (snowflakedb/drivers#3544)
- Fixed `import snowflake.connector` starting native worker threads, which made `connect()` hang in a process forked after the import, such as a gunicorn worker with `preload_app=True`. (snowflakedb/drivers#3647)
- Fixed a hang when opening a result whose chunks are too large for the prefetch memory limit to hold a full prefetch window. (snowflakedb/drivers#3473)
- Fixed a false `Unknown parameter 'use_core_arrow'` warning when `use_core_arrow` is set. (snowflakedb/drivers#3235)
- Fixed Windows Credential Manager rejecting ASCII OAuth tokens over about 1280 characters by storing them as UTF-8 bytes. (snowflakedb/drivers#3352)

Dependencies:

- Bumped `url` to 2.5.9 so a nested `blob:` URL fails the connection origin check when its inner scheme is not `http`, `https`, or `file`. (snowflakedb/drivers#3816)

## 5.2.0 (November 4, 2026)

New features:

- Added support for Python 3.15 and free-threaded Python 3.15t. The pandas extra installs pandas 3 on Python 3.15. (snowflakedb/drivers#2929)
- Added a connection-level `force_microsecond_precision` setting so Arrow and pandas fetches use it when the call omits the argument. (snowflakedb/drivers#3052)
- Added support for `EllipticCurvePrivateKey` objects as `private_key`. (snowflakedb/drivers#3005)
- Added support for a leading `~` in `token_file_path`, so a path such as `~/.snowflake/pat.token` is read from the home directory when loading a PAT, OAuth, or OIDC bearer token. (snowflakedb/drivers#3049)

Changes:

- Removed pandas upper bound dependency constraint on the `[pandas]` extra to allow installation of pandas 3.0.0 and later. (snowflakedb/drivers#2971)
- Changed `split_statements` to apply one delimiter for the whole script, read when the call starts. (snowflakedb/drivers#3043)

Bug fixes:

- Fixed `cursor.execute()` raising `000006: Invalid Snowflake response` for an empty or whitespace-only statement; it now skips the statement with a warning and returns the cursor, as the 4.x connector did. (snowflakedb/drivers#2970)
- Fixed `Error.errorhandler_make_exception` so it constructs only PEP 249 `Error` subclasses. (snowflakedb/drivers#2873)
- Fixed a hang when two threads read their first Arrow result at the same time. (snowflakedb/drivers#2943)
- Fixed the driver resubmitting a running query when the session token expired during a long-running server-side poll; the driver now refreshes the token and retries only the result poll. (snowflakedb/drivers#3127)
- Fixed type hints so `cursor(DictCursor)` remains a `DictCursor` through `execute` and `executemany`, its fetch results and `next()` are dictionaries, and the default `cursor()` is narrowed to a tuple cursor, for both the sync and async cursors. (snowflakedb/drivers#2872)
- Fixed building the Python connector from source on FreeBSD, where the system headers do not define ENODATA. (snowflakedb/drivers#2870)
- Implemented the `service_name` connection property, reading the live `SERVICE_NAME` session parameter from the core driver so the value tracks cluster reassignments made by query responses. (snowflakedb/drivers#3068)
- Fixed an issue where `write_pandas` accepted column names that are not valid unquoted identifiers when `quote_identifiers=False`. (snowflakedb/drivers#2977)
- Fixed `validate_default_parameters=true` not failing login when the specified database, schema, or warehouse does not exist. (snowflakedb/drivers#2974)

Internal changes:

- Typed the Python connection and cursor error handlers as a shared Protocol with a structured payload. (snowflakedb/drivers#2873)

## 5.1.0 (October 21, 2026)

New features:

- Added support for Python 3.14t (free-threaded CPython).

Bug fixes:

- Fixed statement-level TIMEZONE overrides so a registered TIMEZONE can be set on a statement and is sent on the query request.
- Fixed stage uploads and downloads so a failed system certificate load is retried, instead of failing the storage client or skipping the operating-system trust store.
- Changed TLS certificate checks for RUSTSEC-2026-0382 by updating bundled root certificates and distrusting compromised intermediate Certificate Authority (CA) certificates.

Changes:

- Changed login to omit `CLIENT_SESSION_KEEP_ALIVE` and `CLIENT_PREFETCH_THREADS` unless the caller sets them.
- Changed login to send `CLIENT_SESSION_KEEP_ALIVE`, `CLIENT_PREFETCH_THREADS`, `QUERY_TAG`, and a heartbeat frequency clamped to 900–3600 seconds as session parameters, and to send a set `validate_default_parameters` value, true or false, as `CLIENT_VALIDATE_DEFAULT_PARAMETERS`, leaving that parameter off the login request when it is unset.
- Changed login to send `TIMEZONE`, `AUTOCOMMIT`, `CLIENT_TIMESTAMP_TYPE_MAPPING`, `CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX`, `SERVICE_NAME`, `GCS_USE_DOWNSCOPED_CREDENTIAL`, and `CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED` as session parameters when they are set.
- Removed `disable_console_login` and `oauth_disable_console_login`. Passing either connection parameter warns and has no effect, and external browser login always requests the SSO URL from Snowflake.
- Removed `OCSP_MODE` from the login client environment and from connection diagnostics. The driver does not perform OCSP; certificate revocation continues to be reported as `CERT_REVOCATION_CHECK_MODE`.
- Changed GCS PUT to omit the `Content-Encoding` header.

## 5.0.0 (October 15, 2026)

Breaking changes:

- Changed an empty `connections.toml` so connections defined in `config.toml` are kept.
- Changed `ConfigManager` with no `file_path` so reading an option raises `MissingConfigOptionError` instead of `ConfigManagerError`.
- Changed a bare `connect()` so a detected application name — from the `SF_PARTNER` environment variable, or from an imported Streamlit, Jupyter, or `snowbooks` module — takes precedence over `application` in the default connection profile.
- Changed `client_session_keep_alive` and `client_session_keep_alive_heartbeat_frequency` to read-only properties; assigning them raises `AttributeError`.
- Removed `snowflake.connector.config_manager.CONFIG_PARSER`; use `CONFIG_MANAGER`.
- Removed `ConfigManager.add_subparser()` and `ConfigManager._sub_parsers`; use `add_submanager()` and `_sub_managers`.
- Removed the public `Connection.connect()` method; the session is opened when the connection is constructed.
- Removed the `region` connection parameter and `Connection.region`; pass a fully qualified `account` or set `host` instead.
- Removed the `backoff_policy` callable; retry delays are set with `retry_backoff_base_ms`, `retry_backoff_cap_ms`, `retry_backoff_factor`, and `retry_backoff_jitter`, the default initial delay is 250 ms (was 1 s), and the default jitter is decorrelated (was full).
- Removed `Connection.disable_request_pooling`; passing `disable_request_pooling` to `connect()` warns and has no effect.
- Removed the `converter_class` connection parameter and `DefaultConverterClass`; passing `converter_class` raises `ProgrammingError`.
- Changed OAuth login failures for a bad client secret to include the identity provider's error name, such as `invalid_client`, in the exception message.
- Changed session-token login so `master_token` is required and invalid tokens fail in `connect()` instead of on a later request.
- Changed OAuth token and authorization endpoint URL validation to require HTTPS; `http://` is allowed only for loopback addresses.
- Changed external-browser login so a mid-session master-token expiry raises `ReauthenticationRequest` instead of opening the browser again and retrying the query.
- Changed EXTERNALBROWSER login so `disable_console_login` warns and has no effect: the parameter defaults to false, and the driver always requests the SSO URL from Snowflake instead of opening `/console/login`. (snowflakedb/drivers#2723)
- Removed the `password_callback` connection parameter; passing it raises `ProgrammingError`, and an expired password must be changed outside the driver.
- Changed cursor session parameters so a change on one cursor is visible to other cursors on the same connection without those cursors running a query.
- Changed methods on a closed cursor to raise `InterfaceError`; `fetchone`, `fetchmany`, `fetchall`, and `reset` still read rows already buffered on an open cursor after `connection.close()`.
- Changed `fetchone`, `fetchmany`, `fetchall`, and cursor iteration before any query to raise `ProgrammingError` instead of `TypeError`.
- Changed `cursor.execute` so passing `file_stream` on a statement that is not a PUT raises `ProgrammingError`.
- Changed `fetch_pandas_all`, `fetch_pandas_batches`, and the `fetch_arrow_*` methods so a JSON result, such as `SHOW` or `DESCRIBE`, returns a DataFrame or Arrow table instead of raising `NotSupportedError`.
- Changed `executemany()` on an `INSERT` without a `VALUES` clause to raise `ProgrammingError` instead of `InterfaceError`.
- Removed the `create_temp_table` argument from `write_pandas`; pass `table_type='temp'` instead.
- Removed `ResultBatch.session_manager` and `ResultBatch.http_config`.
- Changed result-chunk fetching to always use a thread pool: `client_fetch_use_mp` warns and no longer selects a process pool, and `client_fetch_threads` is a deprecated alias of `client_prefetch_threads`.
- Changed PUT so symlinks in a source path are resolved before upload: a symlinked file is stored under the target file's name, and a relative path that walks through a symlink and `..` can select a different file.
- Removed `iobound_tpe_limit`; passing it to `connect()` warns and has no effect, and `Connection.iobound_tpe_limit` does not exist.
- Changed proxy selection so an explicit `proxy_host`/`proxy_port` or `proxy` URL wins when `HTTP_PROXY`, `HTTPS_PROXY`, or `NO_PROXY` is also set.
- Changed CRL caching so `enable_crl_cache=False` warns and no longer disables it; set both `enable_crl_memory_cache` and `enable_crl_file_cache` to `False` to turn caching off.
- Changed FIPS support so it is available only when the Python connector is installed from source with `SNOWFLAKE_FIPS=1`; see the installation instructions for details. (snowflakedb/drivers#2489)
- Removed support of OCSP certificate validation in favor of CRL validation.
- Removed YAML easy-logging configuration; troubleshooting logs are enabled with the `SNOWFLAKE_TROUBLESHOOTING_ENABLED` environment variable.
- Removed the `snowflake.connector.options` module; importing it raises `ModuleNotFoundError`.
- Removed `snowflake.connector.dbapi` and the authenticator classes previously exported from `snowflake.connector.auth`.
- Removed file-transfer and type-helper exports from `snowflake.connector.constants`, including `FileTransferType`, `ResultStatus`, cloud filesystem labels, part-size constants, the `get_*_types` and `is_*_type_name` helpers, and the Arrow type helpers; `QueryStatus` remains.
- Removed `DownloadMetrics`, `RemoteChunkInfo`, and the chunk-download constants `DOWNLOAD_TIMEOUT`, `MAX_DOWNLOAD_RETRY`, `SSE_C_AES`, `SSE_C_ALGORITHM`, and `SSE_C_KEY` from `snowflake.connector.result_batch`.

New features:

- Added an asyncio-compatible API under `snowflake.connector.aio`, including nonblocking connection, query, fetch, transaction, Arrow, pandas, and async context-manager operations. (snowflakedb/drivers#216)
- Added the `use_core_arrow` connection parameter to opt into native Rust conversion for row, Arrow, and pandas result fetching in the synchronous and asyncio APIs. (snowflakedb/drivers#2523)

Bug fixes:

- Fixed PUT `SOURCE_COMPRESSION=AUTO_DETECT` so a `.deflate` file is recognized as `DEFLATE`.
- Fixed GET so a failed download removes the temporary `.part` file.
- Fixed Azure client-side encryption metadata so `EncryptionAgent.EncryptionAlgorithm` is `AES_CBC_256`.
- Fixed the GET result `file` column so a stage path with more than one directory level reports only the file name.
- Fixed `Connection.is_valid()` so a live `PAT_WITH_EXTERNAL_SESSION` connection returns true.

Changes:

- Changed gzip-compressed PUT uploads to omit the original filename from the gzip header.
- Added support for PUT `SOURCE_COMPRESSION=BROTLI`, including auto-detection of `.br` files.
- Changed the private-key password parameter to `private_key_password`; `private_key_file_pwd` is still accepted and warns.
- Changed the MFA token-caching parameter to `client_store_temporary_credential`; `client_request_mfa_token` is still accepted and warns.
- Changed `connection.rest.request()` to raise `ValueError` for an HTTP method other than `get` or `post`.
- Changed `JSONResultBatch` and `ArrowResultBatch` so `to_arrow()`, `to_pandas()`, and table iteration work on every result batch.
- Changed S3 uploads and downloads in China regions (`cn-*`) to use the AWS SDK's default endpoint when no regional URL and no custom endpoint are set.
- Changed `oauth_enable_refresh_tokens` so it warns and has no effect; a refresh token is used when the identity provider returns one, and `client_store_temporary_credential` controls whether that token is cached on disk.
- Changed `oauth_credentials_in_body=True` so the client id and secret are sent only in the token-request body.
- Changed the connection parameter for S3 regional URLs to `use_s3_regional_url`; `enable_stage_s3_privatelink_for_us_east_1` is still accepted and warns.
- Changed Azure Blob PUT to omit the `Content-Encoding` and `x-ms-blob-content-encoding` headers.
- Changed concurrent interactive logins for the same user and host to share one prompt when `disable_parallel_user_prompt` and `client_store_temporary_credential` are left at their defaults.
- Changed `executemany` to follow the server's array-binding flag instead of detecting `INSERT` in the SQL text; a statement the server does not mark as array-bindable still runs one row at a time.
- Changed Azure PUT and GET so any HTTP 403 refreshes the SAS token and retries.
- Changed a failed Azure SAS refresh so it raises a terminal error instead of retrying without a limit; a rejected token is logged as a warning and a failed refresh as an error.
- Removed the `snowflake.connector.telemetry_oob` module.
- Changed client-side encryption metadata so `KeyWrappingMetadata.EncryptionLibrary` is `Rust(OpenSSL)`.
- Added `parameter` and `validation_code` on errors from connection-configuration validation.
- Changed `fetch_pandas_all` and `fetch_pandas_batches` so extra keyword arguments are passed to Arrow's `to_pandas`; arguments that only `pandas.concat` accepts, such as `sort`, `keys`, and `copy`, raise `TypeError`.
- Changed `login_timeout`, `network_timeout`, and `socket_timeout` so `login_timeout` returns the login budget (120 seconds when unset, previously `None`), `network_timeout` returns `request_timeout` (120 seconds when unset, previously `None`), and `socket_timeout` returns `retry_timeout`; passing `network_timeout` warns and also sets `query_timeout`, passing `socket_timeout` warns and also sets `connect_timeout`, and `retry_timeout` is a total time limit for the attempt rather than a per-read inactivity timeout.
- Changed `cursor._request_id` to warn on use; it returns the same `uuid.UUID` as `cursor.request_id`.
- Changed non-string session parameter values so they are sent as JSON strings.
- Changed binding of an unsupported Python type to raise `ProgrammingError` with errno 255001.
- Added `display_size` for text columns, set to the column's character length.
- Changed `put_get_max_attempts` so any positive integer is used, with no upper limit.
- Changed the default of `client_store_temporary_credential` to true on every platform; an explicit false now disables token caching on macOS and Windows as well.
- Changed the unused connection arguments `dsn`, `session_id`, `support_negative_year`, `json_result_force_utf8_decoding`, `inject_client_pause`, `probe_connection`, `debug_arrow_chunk`, `snowflake_server_dop_cap_for_file_transfer`, and `reraise_error_in_file_transfer_work_function` so they warn and have no effect; `connection.session_id` after login still returns the server-assigned id, and `log_imported_packages` and `log_imported_packages_in_telemetry` are ignored without a warning.
- Changed legacy HTTP error classes so they remain importable from `snowflake.connector.errors`, warn on first use, and are no longer raised: `HttpError`, `InternalServerError`, `ServiceUnavailableError`, `GatewayTimeoutError`, `ForbiddenError`, `RequestTimeoutError`, `BadRequest`, `BadGatewayError`, `MethodNotAllowed`, `TooManyRequests`, `OtherHTTPRetryableError`, `RevocationCheckError`, `RefreshTokenError`, `BindUploadError`, `RequestExceedMaxRetryError`, `TokenExpiredError`, and `PresignedUrlExpiredError`.
