# Changelog

## Upcoming Release

In-progress notes are files under `changelog/unreleased/`.

## 5.0.1 (December 11, 2026)

New features:

- Added the `cleanup_wait` (default 5 seconds) and `abort_request_timeout` (default 30 seconds) connection parameters; `cleanup_wait` bounds how long a cancelled operation waits for its cleanup, such as the query abort request, and `abort_request_timeout` bounds that abort request itself, with `0` removing the limit. (snowflakedb/drivers#3912)
- Added the `SNOWFLAKE_JDBC_RESTRICT_AUTO_URL_OVERRIDES` environment variable and `net.snowflake.jdbc.restrict_auto_url_overrides` system property, which make a `jdbc:snowflake:auto` URL reject parameters such as `host`, `authenticator` and `proxyHost`. (snowflakedb/drivers#4065)

Changes:

- Changed cancellation so that a cancelled operation waits at most `cleanup_wait` for its registered cleanup before reporting the cancellation; this covers query aborts, PUT and stage upload multipart aborts, and get-objects. (snowflakedb/drivers#3912)
- Changed a login that runs past its browser-flow budget to report `authentication_timeout` as the parameter its error names, instead of no parameter. (snowflakedb/drivers#3912)
- Changed query submission to stop starting retries after 300 seconds by
  default or after a longer request_timeout when neither the queryTimeout
  connection property nor Statement.setQueryTimeout is set; with either set,
  that timeout ends the retries and aborts the query. The networkTimeout connection
  property specifies request_timeout in milliseconds and caps general HTTP calls.
  The last retry starts at a random point in the last half of the remaining
  window, up to 30 seconds before it closes with default backoff. The default
  window covers about 270 seconds of retryable failures. Set query_timeout
  to limit total query execution time. (snowflakedb/drivers#3964)
- Changed polls of an accepted query to keep retrying through outages
  until query_timeout or cancellation. Previously each poll stopped
  after 6 attempts; retry_max_attempts no longer limits polls.
  (snowflakedb/drivers#3964)
- Changed `HTTP_CLIENT_SOCKET_TIMEOUT` to apply only to query submission and result polling, where it limits the wait for response headers and gaps between body reads, with a default of 60,000 ms. (snowflakedb/drivers#4099)
- Changed query submission and result polling to retry interrupted response bodies and allow active responses to continue past 300 seconds when no per-attempt timeout is set. (snowflakedb/drivers#4099)
- Fixed ignored `Statement.setQueryTimeout` and `PreparedStatement.setQueryTimeout` calls so a Snowflake timeout reports vendor code 630 and SQLSTATE 57014 (legacy server cancellation was 604 / 57014), and a client deadline reports vendor code 0 and SQLSTATE HYT00 and sends an abort (legacy client cancellation was 200005 / 57014). (snowflakedb/drivers#4098)

Bug fixes:

- Fixed virtual thread carrier pinning while awaiting asynchronous JDBC RPCs by parking on a `CompletableFuture` in Java instead of blocking inside JNI. (snowflakedb/drivers#3919)
- Fixed a panic on macOS when the system configuration store is unavailable during proxy detection. (snowflakedb/drivers#3860)
- Fixed the background refresh of cached certificate revocation lists (CRLs) stopping after its first scheduled refresh with an "invalid key" panic, which left cached CRLs to expire; background refresh now restarts when the driver next sets up a new HTTPS client with CRL checking enabled. (snowflakedb/drivers#3496)
- Fixed GET rejecting files whose name contains `:` on Linux and macOS; `:` is now rejected only on Windows, where it can form drive-relative paths or alternate data streams. (snowflakedb/drivers#4172)
- Improved retry recovery when an HTTP/2 connection silently stops responding. (snowflakedb/drivers#4094)
- Fixed results fetched by query ID, including multi-statement child results, failing when Snowflake held a result request after about two minutes of retries. (snowflakedb/drivers#4108)

## 5.0.0 (December 1, 2026)

New features:

- Added the JDBC properties `HTTP_CLIENT_CONNECTION_TIMEOUT`, `HTTP_CLIENT_SOCKET_TIMEOUT`, and `networkTimeout`, in milliseconds, as whole-second aliases of the connect timeout, the per-attempt timeout, and the non-query request timeout. (snowflakedb/drivers#2936) (snowflakedb/drivers#3859)
- Added the `platformDetectionTimeoutMs` and `disablePlatformDetection` connection properties and the matching `net.snowflake.jdbc.platformDetectionTimeoutMs` and `net.snowflake.jdbc.disablePlatformDetection` JVM system properties, which set the per-probe platform-detection timeout in milliseconds and turn platform detection off. (snowflakedb/drivers#3034) (snowflakedb/drivers#3859)
- Added native IPADDRESS support: results are returned as `java.net.InetAddress`, `ResultSetMetaData` reports `Types.OTHER` with type name `IPADDRESS`, and `InetAddress` values can be bound with `setObject`. (snowflakedb/drivers#2920)
- Added the Loader API (`net.snowflake.client.api.loader`), with the same public surface as snowflake-jdbc 4.x, for bulk INSERT, DELETE, MODIFY, and UPSERT loads through stage files. (snowflakedb/drivers#3622)
- Added `Statement.executeLargeBatch()`. A sequential batch returns one `long` count per command, including counts above `Integer.MAX_VALUE`. A failed batch keeps those counts on `BatchUpdateException.getLargeUpdateCounts()`. `executeBatch()` still returns `int` counts and maps an overflowing count to `SUCCESS_NO_INFO`. (snowflakedb/drivers#2785) (snowflakedb/drivers#3859)
- Added Workload Identity Federation connection properties matching the previous JDBC driver: `workloadIdentityProvider`, `workloadIdentityEntraResource`, `workloadIdentityImpersonationPath`, and `workloadIdentityAwsUseOutboundToken`. (snowflakedb/drivers#2734) (snowflakedb/drivers#3859)
- Added `wif_host` (`wifHost`, `workloadIdentityHost`, `workload_identity_host`). When set, AWS Workload Identity Federation uses that STS endpoint for `GetCallerIdentity`, `AssumeRole`, and outbound `GetWebIdentityToken`. Unset keeps the regional STS hostname. (snowflakedb/drivers#2439) (snowflakedb/drivers#3859)
- Added `authenticator=PAT_WITH_EXTERNAL_SESSION`. A programmatic access token plus `external_session_id` reuses a server-side session without a login request. Later requests send `Authorization: Bearer` and `X-Snowflake-External-Session-ID`. `Connection.isValid` uses those same headers. (snowflakedb/drivers#1996) (snowflakedb/drivers#2600) (snowflakedb/drivers#3859)
- Added `SnowflakeDriver.getFipsStatus()`. It does not open a connection. `isFips()` is true when this binary was built with `fips` and its TLS provider is in FIPS mode. (snowflakedb/drivers#2471) (snowflakedb/drivers#3859)
- Added `Driver.getPropertyInfo` reporting for missing user, password, and proxy fields on standard Snowflake URLs. (snowflakedb/drivers#2024) (snowflakedb/drivers#3859)
- Added `jdbc:snowflake:auto` connection URLs that load a named profile from `connections.toml` / `config.toml` (including `SNOWFLAKE_DEFAULT_CONNECTION_NAME` and a default profile for bare `jdbc:snowflake:auto`). (snowflakedb/drivers#2031) (snowflakedb/drivers#3859)
- Mapped legacy JDBC proxy properties (`useProxy`, `proxyHost`, `proxyPort`, `proxyUser`, `proxyPassword`, `nonProxyHosts`) and JVM `http.proxy*` settings onto core proxy settings. (snowflakedb/drivers#1929) (snowflakedb/drivers#3859)
- Added non-INSERT prepared-batch fallback so those batches execute one row at a time and keep ordered update counts, per-row failures, and batch query IDs. (snowflakedb/drivers#2116) (snowflakedb/drivers#3859)
- Added `GCS_USE_DOWNSCOPED_CREDENTIAL` so a JDBC connection can request downscoped GCS tokens for stage transfers. (snowflakedb/drivers#1994) (snowflakedb/drivers#3859)
- Added Duo push continuation for username/password MFA so a pending Duo challenge can wait for device approval and then finish login. (snowflakedb/drivers#2021) (snowflakedb/drivers#3859)
- Added Azure blob `Content-MD5` on PUT (single Put Blob and Put Block List), hashed in the same streaming pass as SHA-256 and over ciphertext when client-side encryption is on. (snowflakedb/drivers#2232) (snowflakedb/drivers#3859)
- Added an opt-in `fips-tls` build that routes TLS through AWS-LC-FIPS and fails closed if a non-FIPS crypto provider is active. (snowflakedb/drivers#2055) (snowflakedb/drivers#3859)
- Added a `put_compress_level` connection setting that selects the gzip level (0–9) used when PUT `AUTO_COMPRESS` rewrites a file. (snowflakedb/drivers#2083) (snowflakedb/drivers#3859)
- Added a `put_tempdir` connection setting that selects the directory for gzip tempfiles created by PUT `AUTO_COMPRESS`. (snowflakedb/drivers#2084) (snowflakedb/drivers#3859)
- Added a `proxy_scheme` connection parameter so the hop to the proxy can use HTTPS. An `https://` proxy URL and JDBC `proxyProtocol=https` (and JVM `http.proxyProtocol=https`) now open TLS to the proxy instead of HTTP. (snowflakedb/drivers#2013) (snowflakedb/drivers#3859)
- Added support for `SNOWFLAKE_GCS_FORCE_VIRTUAL_STYLE_DOMAINS`. When set to a truthy value, GCS object URLs use virtual-host style even if the stage payload omits `useVirtualUrl`. (snowflakedb/drivers#2053) (snowflakedb/drivers#3859)
- Added a warning when a GET downloads files that share the same destination basename, so a later file no longer overwrites an earlier one with no indication. (snowflakedb/drivers#1651) (snowflakedb/drivers#3859)
- Added a `cwd` statement option that resolves relative local paths in PUT and GET against a caller-supplied directory. (snowflakedb/drivers#1932) (snowflakedb/drivers#3859)
- Added an `extra_root_store_path` connection parameter that extends the default TLS root store with certificates from a PEM bundle; `custom_root_store_path` still replaces the store. (snowflakedb/drivers#1827) (snowflakedb/drivers#3859)
- Added `retryReason` on retried query requests (HTTP status, or 0 for transport failures), enabled by default with `retryCount`. Set `include_retry_reason` to false to suppress it. (snowflakedb/drivers#1568) (snowflakedb/drivers#3859)
- Added file-level parallelism for PUT and GET, bounded by the statement `PARALLEL` value; result rows keep original file order. (snowflakedb/drivers#1449) (snowflakedb/drivers#1451) (snowflakedb/drivers#3859)
- Added a `connections_file_path` connection parameter so a named profile is loaded from the given `connections.toml` instead of only `SNOWFLAKE_HOME` / the platform config directory. (snowflakedb/drivers#1876) (snowflakedb/drivers#3859)
- Added `ResultSet.getArray` support for VECTOR columns, returning the vector elements as a Java array. (snowflakedb/drivers#1022) (snowflakedb/drivers#3859)
- Added stage (`SYSTEM$BIND`) array binding for large batch inserts: when a batch's total bound cells (rows × columns) reach `CLIENT_STAGE_ARRAY_BINDING_THRESHOLD` (server default 65280), bindings upload to the bind stage as CSV instead of inlining as JSON. (snowflakedb/drivers#1362) (snowflakedb/drivers#3859)
- Added enforcement of the `enablePutGet` connection property and the `JDBC_ENABLE_PUT_GET` session parameter; when either is false, executing a PUT/GET fails with "File transfers have been disabled.", matching legacy JDBC. (snowflakedb/drivers#1365) (snowflakedb/drivers#3859)
- Added server-side abort when an in-flight synchronous query is cancelled, so the running query is cleaned up rather than left orphaned. (snowflakedb/drivers#1227) (snowflakedb/drivers#3859)
- Added server-side abort when an in-flight async submission is cancelled, so a cancelled async execute aborts the submitted query instead of orphaning an unreachable one. (snowflakedb/drivers#1549) (snowflakedb/drivers#3859)
- Added cancellation of an in-flight result-set fetch and query-status poll from another thread. (snowflakedb/drivers#1512) (snowflakedb/drivers#3859)
- Added cancellation of an in-flight get-query-result fetch and send-HTTP-request call from another thread. (snowflakedb/drivers#1538) (snowflakedb/drivers#3859)
- Added cancellation of an in-flight token request and Workload Identity Federation attestation from another thread. (snowflakedb/drivers#1540) (snowflakedb/drivers#3859)
- Added cancellation of an in-flight statement prepare from another thread. (snowflakedb/drivers#1463) (snowflakedb/drivers#3859)
- Added a `secondary_roles` connection parameter that sets secondary-role activation at login (`ALL` or `NONE`) without relying on `DEFAULT_SECONDARY_ROLES`. (snowflakedb/drivers#954) (snowflakedb/drivers#3859)
- Added `ResultSet.getCharacterStream` by column index and label (returns a `StringReader`, or null for SQL NULL). (snowflakedb/drivers#1110) (snowflakedb/drivers#3859)
- Added `ResultSet.getClob` by column index and label (wraps the column string in `SnowflakeClob`, or null for SQL NULL). (snowflakedb/drivers#1111) (snowflakedb/drivers#3859)
- Added cancellable connection initialization: `ConnectionInit` is an async-first RPC with JNI submit/await/cancel so connect can be aborted from another thread. (snowflakedb/drivers#909) (snowflakedb/drivers#3859)
- Added server-side query cancel: in-flight `requestId`/`sqlText` are captured at submit time, and a `StatementCancel` RPC aborts the query via `POST /queries/v1/abort-request`. (snowflakedb/drivers#628) (snowflakedb/drivers#3859)
- Added chunked `uploadStream` / `downloadStream` so JDBC streams data in bounded chunks instead of buffering the whole payload. (snowflakedb/drivers#782) (snowflakedb/drivers#3859)
- Expanded `SnowflakeDataSource` with pool-oriented configuration (timeouts, retries, proxy, tracing, diagnostics, decimal/date knobs) plus OAuth token and PAT setters. (snowflakedb/drivers#847) (snowflakedb/drivers#857) (snowflakedb/drivers#3859)
- Added automatic authenticator promotion on `SnowflakeDataSource` when setters imply PAT, JWT, MFA, OAuth, or external-browser auth. (snowflakedb/drivers#858) (snowflakedb/drivers#3859)
- Added JDBC acceptance of Java-style TLS version names (`TLSv1.2` / `TLSv1.3`) for `min_tls_version` / `max_tls_version`, normalized to the core `tls12` / `tls13` values. (snowflakedb/drivers#980) (snowflakedb/drivers#3859)
- Added a standalone `WifCreateAttestation` RPC, including impersonation chains (AWS AssumeRole, GCP delegation, Azure SP), so callers can mint a Workload Identity Federation attestation without an active connection. (snowflakedb/drivers#1027) (snowflakedb/drivers#3859)
- Added opt-in `skip_upload_on_content_match` for S3 PUT with `OVERWRITE=TRUE`, skipping the upload when the remote `sfc-digest` already matches. (snowflakedb/drivers#719) (snowflakedb/drivers#3859)
- Added Azure Blob and GCS stage transfers through the driver HTTP proxy. (snowflakedb/drivers#824) (snowflakedb/drivers#3859)
- Added `request_id` on query-execution errors (alongside server `query_id`). (snowflakedb/drivers#714) (snowflakedb/drivers#3859)
- Added `AuthenticatorType`, `SnowflakeConnection.submitTelemetry`, `SnowflakeDriver.INSTANCE`, `EMPTY_PROPERTIES`, `connect()`, `getPatchVersion()` and `getImplementationVersion()`, additional `SnowflakeSQLException` constructors, and `setAsyncQueryTimeout` support to match snowflake-jdbc. (snowflakedb/drivers#3653)
- Added a `windows-aarch_64` thin jar and a Windows ARM64 native in the fat jar. (snowflakedb/drivers#3810)

Changes:

- Changed `SNOWFLAKE_DISABLE_PLATFORM_DETECTION` to disable platform detection only for the literal value `true`, so `1` no longer disables it. (snowflakedb/drivers#3034) (snowflakedb/drivers#3859)
- Aligned `ErrorCode` and the errors this driver raises with snowflake-jdbc by adding its constants, renaming `INVALID_CONNECTION_STRING` to `INVALID_CONNECT_STRING` and `UPDATE_API_WITH_RESULT_SET` to `UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API`, changing `getMessageCode()` to return `Integer`, moving `NATIVE_LIBRARY_LOAD_FAILED` from 200068 to 200900, and reporting snowflake-jdbc's vendor codes, SQLSTATEs and messages for matching errors, including `PreparedStatement.execute(String)`, `executeUpdate(String)` and `addBatch(String)` throwing 200042, while closed-statement and value-conversion errors carry no SQLSTATE so connection pools do not evict the connection. (snowflakedb/drivers#3581)
- Changed the driver to load its native library when `SnowflakeDriver` is initialized, so the first `connect()` does not pay for extracting and loading it. (snowflakedb/drivers#3479)
- Named the FIPS jar coordinates in native-library load errors, and described a glibc-only jar when a musl host finds no musl native. (snowflakedb/drivers#3523)
- Changed PUT to resolve relative local source paths to an absolute, canonical form (resolving `..` segments and symlinks) before upload, matching legacy JDBC's `getCanonicalPath`. (snowflakedb/drivers#666) (snowflakedb/drivers#3859)
- Restricted `AUTHENTICATOR=WORKLOAD_IDENTITY` to recognized Snowflake hosts (`*.snowflakecomputing.com` / `.cn` / `.mil`); `SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES` can extend the list. (snowflakedb/drivers#938) (snowflakedb/drivers#3859)
- Improved driver performance by building the native library optimized for speed, at the cost of a larger package size. (snowflakedb/drivers#3175) (snowflakedb/drivers#3859)
- Implemented `Statement.cancel()` and `Statement.getMaxFieldSize()`, and made `setMaxFieldSize`, `setPoolable(true)`, `closeOnCompletion` and `isCloseOnCompletion` throw `SQLFeatureNotSupportedException` as in snowflake-jdbc. (snowflakedb/drivers#3648)
- Changed the TLS handshake to send a classical key share first so the ClientHello fits in one packet, with the new `tls_prefer_post_quantum` connection parameter restoring the post-quantum-first order. (snowflakedb/drivers#3366)

Bug fixes:

- Fixed result set fetches hanging indefinitely when a chunk download stalls; downloads now time out after 30 seconds without data and are retried, configurable with `chunkDownloadReadTimeout`. (snowflakedb/drivers#3202) (snowflakedb/drivers#3859)
- Fixed result chunk download retries ignoring `maxHttpRetries` (`retry_max_attempts`) and `retry_backoff_*` connection settings. (snowflakedb/drivers#3514)
- Mapped the 4.x connection properties `ENABLE_DIAGNOSTICS` and `DIAGNOSTICS_ALLOWLIST_FILE` onto connectivity diagnostics. (snowflakedb/drivers#3564)
- Fixed `downloadStream` returning a different stage file whose name starts with the requested name; a request that matches more than one stage file now fails with error 200065 as in snowflake-jdbc. (snowflakedb/drivers#3714)
- Fixed `snowflake-jdbc-native-all` silencing an application's SLF4J 1.7 logging by leaving `slf4j-api` out of the fat jar. (snowflakedb/drivers#3461)
- Fixed `Statement.executeLargeUpdate`, `Statement.getLargeUpdateCount()`, and `PreparedStatement.executeLargeUpdate()` throwing `UnsupportedOperationException`: they now return the affected-row count as a long, and `Statement.executeLargeUpdate` with generated-keys flags, column indexes, or column names runs only with `NO_GENERATED_KEYS` and throws `SQLFeatureNotSupportedException` for the rest, as in JDBC 4.x. (snowflakedb/drivers#3225) (snowflakedb/drivers#3859)
- Fixed Azure workload identity authentication on Azure ML by requesting the token from `MSI_ENDPOINT` with the protocol Azure ML expects, using `DEFAULT_IDENTITY_CLIENT_ID` when no managed identity client ID is set, and falling back to IMDS when `MSI_ENDPOINT` or `MSI_SECRET` is empty. (snowflakedb/drivers#3248)
- Fixed Azure workload identity login ignoring `AZURE_CLIENT_ID` when selecting the managed identity. `MANAGED_IDENTITY_CLIENT_ID` still takes precedence. (snowflakedb/drivers#3248)
- Fixed a synchronous query that is still running at its second or later session-token expiry failing with `390112 Session expired - reauthentication required`; the driver now refreshes the session at every expiry while it waits for the result. (snowflakedb/drivers#3315)
- Fixed a session-token expiry while waiting on an async-execution-mode query or a metadata (`SHOW`) query re-sending the statement; the driver now retries only the request that hit the expiry and keeps waiting on the same query. (snowflakedb/drivers#3315)
- Fixed `Statement.setMaxRows` being ignored, so query results are now limited to the requested number of rows. (snowflakedb/drivers#3707)
- Fixed Java 8 failing with `NoSuchMethodError` on the first statement that returns results. (snowflakedb/drivers#3459)
- Fixed the 4.x `CERT_REVOCATION_CHECK_MODE` and `ALLOW_CERTIFICATES_WITHOUT_CRL_URL` connection properties being ignored, and accepted the CRL cache settings `ENABLE_CRL_IN_MEMORY_CACHING`, `ENABLE_CRL_DISK_CACHING`, `CRL_CACHE_VALIDITY_TIME`, and `CRL_RESPONSE_CACHE_DIR` as connection properties. (snowflakedb/drivers#3463)
- Fixed GS login-rejection SQLSTATE to `08001`, matching snowflake-jdbc. (snowflakedb/drivers#3518)
- Improved native-library load errors so a missing resource, a failed extract, and a failed `System.load` each report their own cause. (snowflakedb/drivers#3479)
- Reclaimed leftover JDBC native-library copies under the JVM temp directory after a crash or a Windows run that could not delete a loaded DLL. (snowflakedb/drivers#3488)
- Fixed stage transfer failures so they report the same vendor code and SQLState as the previous JDBC driver: stage upload 200066 / XX000, stage download 200067 / XX000, network 200015 / 58030, and a full local disk or other I/O error 200016 / 58000. A disabled file transfer still reports no vendor code. (snowflakedb/drivers#2507) (snowflakedb/drivers#3859)
- Fixed a statement used after its connection is closed. It now reports `CONNECTION_CLOSED` (SQLState 08003, vendor code 200052) with the message `Connection is closed`. Closing the connection closes its statements first, and that path reports the same error. (snowflakedb/drivers#3859)
- Fixed Workload Identity connect failures so configuration and attestation errors report SQLState 08000 and vendor code 200071. A missing provider or token reports error number 251007. (snowflakedb/drivers#3859)
- Fixed native handle leaks. Closing a connection, statement, or result set releases its core handle, and so does dropping the object while the parent stays open. An open download stream keeps the connection reachable until the stream is closed. (snowflakedb/drivers#2431) (snowflakedb/drivers#2432) (snowflakedb/drivers#2433) (snowflakedb/drivers#3859)
- Fixed an explicit `validate_default_parameters=false`. Login now sends it as `CLIENT_VALIDATE_DEFAULT_PARAMETERS=false`. Previously only `true` was sent, so an explicit `false` never reached the server. The parameter is still left off the login request when it is unset. (snowflakedb/drivers#2722) (snowflakedb/drivers#3859)
- Fixed GCS PUT so it omits `Content-Encoding` instead of sending an empty value. S3 PUT continues to omit it. Storing `gzip` would make GCS serve the object uncompressed to a client that does not send `Accept-Encoding: gzip`. (snowflakedb/drivers#2826) (snowflakedb/drivers#3859)
- Fixed FIPS builds so a private key encrypted with 3DES-CBC is rejected. A standard build still unwraps those keys. Re-encrypt with `openssl pkcs8 -topk8 -v2 aes-256-cbc`. (snowflakedb/drivers#2488) (snowflakedb/drivers#3859)
- Updated bundled root certificates and removed outdated intermediate certificate authority entries. (snowflakedb/drivers#2859) (snowflakedb/drivers#3859)
- Fixed array-bind execute failing when `SYSTEM$BIND` stage creation is disabled; the driver now retries the same statement with inline JSON bindings. (snowflakedb/drivers#1861) (snowflakedb/drivers#3859)
- Fixed GCS `downloadStream` for a missing object so it reports SQLState 02000 / vendor code 200008 instead of collapsing to an invalid-argument error. (snowflakedb/drivers#2056) (snowflakedb/drivers#3859)
- Fixed native Okta login discarding Snowflake's reason when the configured authenticator URL is rejected. The server's rejection message is now included in the error. (snowflakedb/drivers#2037) (snowflakedb/drivers#3859)
- Fixed connection-string parsing so a global host with no account locator, and an `account` query value that contains `=`, are rejected. (snowflakedb/drivers#2029) (snowflakedb/drivers#3859)
- Fixed `SQLException` mapping dropping suppressed cleanup failures. (snowflakedb/drivers#2028) (snowflakedb/drivers#3859)
- Fixed statement prepare failing with server error 000007 (statement not preparable) for statements the server only accepts for direct execution, such as `ALTER SESSION` and `COMMIT`; prepare now returns empty metadata and the statement runs on execute. (snowflakedb/drivers#2320) (snowflakedb/drivers#3859)
- Changed the external-browser callback listener to accept CORS `Origin` headers only from the connected Snowflake account host. (snowflakedb/drivers#2120) (snowflakedb/drivers#3859)
- Fixed intermittent key-pair connect failures on Windows when OpenSSL JWT signing ran after the rustls/aws-lc TLS client was initialized on the connect path. (snowflakedb/drivers#2073) (snowflakedb/drivers#3859)
- Fixed GET downloads from an S3-backed stage returning undecrypted, unreadable data for files written by a server-side unload (e.g. `COPY INTO` with `SINGLE=TRUE`) onto a client-side-encrypted stage, without treating git-stage objects as client-side-encrypted. (snowflakedb/drivers#1942) (snowflakedb/drivers#3859)
- Fixed GET of a client-side-encrypted S3 object with a corrupted key-wrap header writing ciphertext as a successful download; that case now fails the GET. (snowflakedb/drivers#1942) (snowflakedb/drivers#3859)
- Fixed large S3 uploads restarting from the beginning when stage credentials expired mid-transfer. The driver now refreshes the credentials and retries only the failed part. (snowflakedb/drivers#1928) (snowflakedb/drivers#3859)
- Fixed large GCS uploads restarting from the beginning when an access token expired mid-transfer. The driver now refreshes the token and retries the whole object PUT. (snowflakedb/drivers#1923) (snowflakedb/drivers#3859)
- Fixed describe-only PREPARE dropping bind values, so a parameterized `CALL` can compile the same way `execute()` does. (snowflakedb/drivers#1813) (snowflakedb/drivers#3859)
- Fixed query-context caching so a new entry displaces an existing entry with the same priority. (snowflakedb/drivers#2200) (snowflakedb/drivers#3859)
- Fixed `ResultSet.getString()` on BINARY so values are encoded with the session `BINARY_OUTPUT_FORMAT` (HEX by default, BASE64 when set) instead of being treated as character data. (snowflakedb/drivers#1590) (snowflakedb/drivers#3859)
- Fixed `ResultSet.getObject()` so scale-0 numbers follow `JDBC_ARROW_TREAT_DECIMAL_AS_INT` (OR'd with `JDBC_TREAT_DECIMAL_AS_INT`). (snowflakedb/drivers#1601) (snowflakedb/drivers#3859)
- Fixed large-batch DATE, TIMESTAMP_LTZ, and TIMESTAMP_NTZ stage bindings so CSV values are formatted for `SYSTEM$BIND` instead of uploading raw epoch units. (snowflakedb/drivers#1572) (snowflakedb/drivers#3859)
- Fixed large-batch TIME stage bindings so values parse as TIME instead of being rejected (`Can't parse '…' as time with format 'AUTO'`). (snowflakedb/drivers#1596) (snowflakedb/drivers#3859)
- Fixed session-parameter reads so typed bool/int values from the server are used instead of string-only lookups. (snowflakedb/drivers#1341) (snowflakedb/drivers#3859)
- Fixed file operations on S3 external stages without a storage integration by allowing the session token to be absent. (snowflakedb/drivers#1950) (snowflakedb/drivers#3859)
- Fixed Azure GET downloads being silently corrupted by transparent gzip decompression of the response body. (snowflakedb/drivers#1906) (snowflakedb/drivers#3859)
- Fixed OAuth refresh tokens being dropped after a successful refresh when token rotation is off; the existing refresh token is retained when the response omits a new one. (snowflakedb/drivers#1902) (snowflakedb/drivers#3859)
- Fixed statement-level parameters (for example `DATE_INPUT_FORMAT`) being silently ignored instead of sent to the server. (snowflakedb/drivers#1796) (snowflakedb/drivers#3859)
- Fixed session parameter and final-name caches staying stale after COMMIT/ROLLBACK by always merging session state from successful query responses. (snowflakedb/drivers#1913) (snowflakedb/drivers#3859)
- Fixed queries returning a MAP column failing with `Unsupported column type 'MAP'`. (snowflakedb/drivers#1666) (snowflakedb/drivers#3859)
- Fixed queries returning a FILE column failing with `Unsupported column type 'FILE'`. (snowflakedb/drivers#1697) (snowflakedb/drivers#3859)
- Fixed connections failing when `CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY` was outside 900–3600 seconds; the value is clamped before login. (snowflakedb/drivers#1780) (snowflakedb/drivers#3859)
- Changed the file-based token cache to report and skip a cache file whose mode is not 0600 instead of changing its mode and using it. (snowflakedb/drivers#1793) (snowflakedb/drivers#3859)
- Restored `ISA` and `CORE_VERSION` on the login `CLIENT_ENVIRONMENT` object. (snowflakedb/drivers#1836) (snowflakedb/drivers#3859)
- Fixed `is_closed` being set before the session had actually closed. (snowflakedb/drivers#1683) (snowflakedb/drivers#3859)
- Changed log output to omit OAuth `CLIENT_ID` and AWS access-key IDs. (snowflakedb/drivers#1840) (snowflakedb/drivers#3859)
- Fixed `getTimestamp()` on a TIME column shifting the wall-clock by the JVM default timezone offset; it now anchors at the epoch in UTC and renders stably regardless of JVM timezone. (snowflakedb/drivers#1493) (snowflakedb/drivers#3859)
- Fixed prepared-statement timestamp binds throwing when the session timestamp type mapping used lowercase names such as `timestamp_ntz`. (snowflakedb/drivers#1571) (snowflakedb/drivers#3859)
- Fixed negative sub-second timestamps on the JSON result-format path decoding one second in the future, so instants just before 1970-01-01 now match legacy JDBC. (snowflakedb/drivers#1498) (snowflakedb/drivers#3859)
- Fixed `getUpdateCount()` after a `COPY INTO` reporting the status-row/file count instead of the summed `rows_loaded`, matching legacy JDBC. (snowflakedb/drivers#1387) (snowflakedb/drivers#3859)
- Fixed PUT with `SOURCE_COMPRESSION=AUTO_DETECT` on an unsupported codec (for example `xz`) throwing instead of recording a per-file ERROR row, matching legacy snowflake-jdbc including vendor code 200004. (snowflakedb/drivers#1092) (snowflakedb/drivers#3859)
- Fixed client-side PUT/GET failures reporting vendor code 0; they now map to legacy JDBC codes 200008 / 200004. (snowflakedb/drivers#1091) (snowflakedb/drivers#3859)
- Fixed `SnowflakeStatement.setBatchID` throwing `NotImplementedException`; it is now a deprecated no-op, matching legacy JDBC where it only tagged unused telemetry. (snowflakedb/drivers#1037) (snowflakedb/drivers#3859)
- Fixed OAuth/MFA token-cache collisions across accounts, roles, and drivers by switching to a versioned hashed cache key (`SnowflakeTokenCache.v2…`). Existing v1 entries are ignored; the next connection re-authenticates and writes v2. (snowflakedb/drivers#735) (snowflakedb/drivers#3859)
- Fixed string `private_key` to accept plaintext PEM, not only base64-encoded material. (snowflakedb/drivers#953) (snowflakedb/drivers#3859)
- Fixed GS responses with explicit `"data": null` (for example COMMIT/ROLLBACK with no transaction) failing serde with an opaque error. (snowflakedb/drivers#928) (snowflakedb/drivers#3859)
- Fixed GCS PUT with `OVERWRITE=TRUE` skipping a content-matched upload even when `skip_upload_on_content_match` was off; skip is now opt-in on all three clouds. (snowflakedb/drivers#728) (snowflakedb/drivers#3859)
- Fixed Azure multipart PUT restarting the whole file after an expired-SAS 403; the driver now refreshes the SAS and retries the failed block. (snowflakedb/drivers#745) (snowflakedb/drivers#3859)
- Changed `TlsError::ProxyBuild` Debug output to omit proxy credentials. (snowflakedb/drivers#1116) (snowflakedb/drivers#3859)
- Changed SSE ranged-download files on Unix to be created with owner-only 0600 permissions. (snowflakedb/drivers#820) (snowflakedb/drivers#3859)
- Registered the JDBC connection URL as a driver parameter so a plain connect no longer logs it as unknown. (snowflakedb/drivers#3480)
- Fixed `Statement.getGeneratedKeys()` throwing `SQLFeatureNotSupportedException`. It returns an empty result set whose getters return type defaults (`getLong` is 0, `getString` is `""`), as in JDBC 4.x. `Statement.execute` and `Statement.executeUpdate` with `Statement.RETURN_GENERATED_KEYS`, column indexes, or column names throw `SQLFeatureNotSupportedException`, as in JDBC 4.x. (snowflakedb/drivers#3167) (snowflakedb/drivers#3859)
- Fixed `Connection.prepareStatement` with `Statement.RETURN_GENERATED_KEYS`, column indexes, or column names reporting SQLState `0A000` and vendor code `200035`, which made connection pools such as HikariCP evict the connection. It now reports no SQLState and vendor code 0, as in JDBC 4.x. The same SQLState change applies to `setTypeMap`, `setHoldability`, savepoints, `createBlob`, `createNClob`, `createSQLXML`, and `createStruct`. Transaction isolation and unsupported ResultSet type, concurrency, or holdability still report `0A000` / `200035`, as in JDBC 4.x. (snowflakedb/drivers#3167) (snowflakedb/drivers#3859)
- Fixed JDBC fetch and bind loops recording an api-usage telemetry event on every `ResultSetMetaData` accessor, `ResultSet.getClob`, VECTOR `getArray`, and `PreparedStatement` setter call. (snowflakedb/drivers#3234) (snowflakedb/drivers#3859)
- Fixed `uploadStream` and `downloadStream` failing when the stage name has no leading `@`, as in 4.x. (snowflakedb/drivers#3458)

Internal changes:

- Reused a thread-local calendar when converting Arrow timestamps instead of allocating one per cell. (snowflakedb/drivers#3367)
- Changed JDBC result sets to decode their first Arrow batch while the result set is built, so that cost is part of execute rather than fetch. (snowflakedb/drivers#3363)
- Added internal helpers for the Loader API port: `onError` validation, a root-cause lookup that stops at the `SnowflakeSQLException`, and CSV value formatting. (snowflakedb/drivers#3621)
- Taught the bundled native library loader to extract and load the companion libraries listed in a per-platform `companions.txt` before `jdbc_bridge`, and added a `-Pfips` Gradle build that packages the FIPS natives under the `snowflake-jdbc-native-fips` and `snowflake-jdbc-native-all-fips` coordinates. (snowflakedb/drivers#3523)

## 5.0.0-RC2 (November 10, 2026)

New features:

- Added the JDBC properties `HTTP_CLIENT_CONNECTION_TIMEOUT`, `HTTP_CLIENT_SOCKET_TIMEOUT`, and `networkTimeout`, in milliseconds, as whole-second aliases of the connect timeout, the per-attempt timeout, and the non-query request timeout. (snowflakedb/drivers#2936)
- Added the `platformDetectionTimeoutMs` and `disablePlatformDetection` connection properties and the matching `net.snowflake.jdbc.platformDetectionTimeoutMs` and `net.snowflake.jdbc.disablePlatformDetection` JVM system properties, which set the per-probe platform-detection timeout in milliseconds and turn platform detection off. (snowflakedb/drivers#3034)

Changes:

- Changed `SNOWFLAKE_DISABLE_PLATFORM_DETECTION` to disable platform detection only for the literal value `true`, so `1` no longer disables it. (snowflakedb/drivers#3034)
- Improved driver performance by building the native library optimized for speed, at the cost of a larger package size. (snowflakedb/drivers#3175)

Bug fixes:

- Fixed result set fetches hanging indefinitely when a chunk download stalls; downloads now time out after 30 seconds without data and are retried, configurable with `chunkDownloadReadTimeout`. (snowflakedb/drivers#3202)
- Fixed `Statement.executeLargeUpdate`, `Statement.getLargeUpdateCount()`, and `PreparedStatement.executeLargeUpdate()` throwing `UnsupportedOperationException`: they now return the affected-row count as a long, and `Statement.executeLargeUpdate` with generated-keys flags, column indexes, or column names runs only with `NO_GENERATED_KEYS` and throws `SQLFeatureNotSupportedException` for the rest, as in JDBC 4.x. (snowflakedb/drivers#3225)
- Fixed `Statement.getGeneratedKeys()` throwing `SQLFeatureNotSupportedException`. It returns an empty result set whose getters return type defaults (`getLong` is 0, `getString` is `""`), as in JDBC 4.x. `Statement.execute` and `Statement.executeUpdate` with `Statement.RETURN_GENERATED_KEYS`, column indexes, or column names throw `SQLFeatureNotSupportedException`, as in JDBC 4.x. (snowflakedb/drivers#3167)
- Fixed `Connection.prepareStatement` with `Statement.RETURN_GENERATED_KEYS`, column indexes, or column names reporting SQLState `0A000` and vendor code `200035`, which made connection pools such as HikariCP evict the connection. It now reports no SQLState and vendor code 0, as in JDBC 4.x. The same SQLState change applies to `setTypeMap`, `setHoldability`, savepoints, `createBlob`, `createNClob`, `createSQLXML`, and `createStruct`. Transaction isolation and unsupported ResultSet type, concurrency, or holdability still report `0A000` / `200035`, as in JDBC 4.x. (snowflakedb/drivers#3167)
- Fixed JDBC fetch and bind loops recording an api-usage telemetry event on every `ResultSetMetaData` accessor, `ResultSet.getClob`, VECTOR `getArray`, and `PreparedStatement` setter call. (snowflakedb/drivers#3234)
