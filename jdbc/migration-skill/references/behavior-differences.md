# Behavior differences between JDBC 4.x and 5.x

Generated from the driver's behavior-difference catalog. Do not edit by hand.
It lists the 48 differences that can make existing 4.x application code fail or behave differently on 5.x.
Quote the ID of each difference you handled in your migration report.

## Index

| ID | Area | Impact | Title |
| --- | --- | --- | --- |
| `mfa-token-cache-param-consolidated` | auth | high | MFA token caching parameter consolidated; clientRequestMfaToken removed |
| `fips-rejects-3des-and-traditional-pem` | auth | medium | FIPS jars reject 3DES-encrypted PKCS#8 and traditional encrypted PEM private keys |
| `oauth-auth-code-config-validation-deferred` | auth | low | OAuth authorization-code login no longer rejects an https redirect URI, a single endpoint URL, or unset client credentials at connect |
| `oauth-client-credentials-missing-params-error` | auth | low | OAUTH_CLIENT_CREDENTIALS missing-parameter error text |
| `oauth-endpoints-require-https` | auth | low | OAuth token/authorization endpoint URLs must use HTTPS (non-loopback http rejected) |
| `oidc-impersonation-path-rejected` | auth | low | An impersonation path with the OIDC workload-identity provider fails instead of being ignored |
| `wif-aws-external-id-not-sent` | auth | low | workloadIdentityAwsExternalId always fails the connection instead of being sent as the STS ExternalId |
| `wif-connect-errors-omit-sqlstate` | auth | low | A local workload-identity connect failure reports a null SQLSTATE and vendor code 0 instead of 08000 and 200071 |
| `wif-params-require-workload-identity` | auth | low | A workload-identity setting under another authenticator fails the connection instead of being ignored |
| `auto-configuration-shared-profiles` | config | medium | An auto-configuration profile resolves from config.toml and validates strictly, and six JDBC-only option spellings stop applying |
| `datasource-trimmed-setters` | config | medium | Nine DataSource setters present on the old driver do not exist on the new driver |
| `easy-logging-not-supported` | config | medium | Easy Logging (sf_client_config.json) is not supported |
| `fips-no-bouncycastle-jvm-provider` | config | medium | FIPS jars neither bring nor use BouncyCastle FIPS |
| `datasource-get-properties-returns-copy` | config | low | DataSource.getProperties() returns a copy instead of the live map |
| `empty-properties-read-only` | config | low | SnowflakeDriver.EMPTY_PROPERTIES is read-only |
| `fips-linux-jars-glibc-only` | config | low | FIPS jars do not run on musl Linux (Alpine) |
| `http-headers-customizer-not-ported` | config | low | HttpHeadersCustomizer and its DataSource setter do not exist on the new driver |
| `max-http-retries-maps-to-retry-max-attempts` | config | low | maxHttpRetries counts total attempts, defaults to 6, and no longer treats 0 as unlimited |
| `property-info-validates-proxy-alias-types` | config | low | getPropertyInfo rejects a non-string proxy_host or proxy_port instead of passing it through |
| `timeout-properties-whole-seconds` | config | low | Millisecond timeout properties apply in whole seconds |
| `ocsp-not-supported` | connection | medium | OCSP revocation checking and setOcspFailOpen do not exist on the new driver |
| `get-network-timeout-returns-zero` | connection | low | Connection.getNetworkTimeout() returns 0 instead of the value passed to setNetworkTimeout |
| `http-attempt-wall-clock-timeout` | connection | low | HTTP_CLIENT_SOCKET_TIMEOUT limits each request attempt's total time instead of the wait between packets |
| `jvm-socks-properties-ignored` | connection | low | The JVM SOCKS system properties do not route the new driver's connections |
| `non-proxy-hosts-matches-subdomains` | connection | low | A nonProxyHosts domain entry bypasses the apex and its subdomains instead of matching as a Java glob |
| `submit-telemetry-null-throws-sqlexception` | connection | low | submitTelemetry(null) throws SnowflakeSQLException instead of IllegalArgumentException |
| `error-codes-not-raised` | errors | medium | Many snowflake-jdbc error codes are never raised |
| `closed-statement-and-value-conversion-errors-carry-no-sqlstate` | errors | low | Closed-statement and value-conversion errors carry no SQLSTATE where snowflake-jdbc reports 0A000 |
| `malformed-connection-string-redacted` | errors | low | getPropertyInfo on a malformed connection string omits the URL from the error message |
| `unmatched-vendor-code-renders-bare-code` | errors | low | SnowflakeSQLException message for a vendor code without an ErrorCode is the code instead of !<code>! |
| `get-files-owner-only-permissions` | put-get | low | A GET-downloaded file is mode 0600 on Unix instead of following the process umask |
| `put-canonicalizes-relative-paths` | put-get | low | PUT canonicalizes a literal source path, so a named symlink is staged under its target's name |
| `size-columns-report-bigint` | put-get | low | PUT/GET size columns report BIGINT instead of DECIMAL |
| `unset-put-get-max-retries-retries-6-times` | put-get | low | Unset putGetMaxRetries retries 6 times |
| `batch-query-ids-align-with-update-counts` | query | high | getBatchQueryIDs positional alignment with updateCounts |
| `execute-batch-update-count-overflow` | query | high | Statement.executeBatch update-count int overflow |
| `array-bind-batch-throws-batch-update-exception` | query | medium | A failed array-bind executeBatch throws BatchUpdateException instead of SnowflakeSQLException |
| `execute-batch-clears-update-count` | query | medium | executeBatch clears getUpdateCount on return |
| `add-batch-rejects-missing-parameters` | query | low | addBatch rejects rows with missing placeholder values |
| `multistatement-query-id-is-parent` | query | low | Statement.getQueryID() after a synchronous multistatement returns the parent query ID instead of the first child's |
| `statement-query-timeout` | query | low | Statement query timeout cancellation errors |
| `update-count-after-result-set-query` | query | low | getUpdateCount() after executeQuery returns -1 instead of the previous statement's count |
| `arrow-treat-decimal-as-int-applies-to-json` | types | low | JDBC_ARROW_TREAT_DECIMAL_AS_INT changes JSON results instead of applying to Arrow results only |
| `clob-free-invalidates-handle` | types | low | SnowflakeClob.free invalidates the handle; old driver keeps it usable |
| `clob-position-searches-forward` | types | low | SnowflakeClob.position searches forward; old driver searches backward |
| `clob-set-ascii-stream-writes-characters` | types | low | SnowflakeClob.setAsciiStream writes characters; old driver writes decimal text |
| `clob-set-string-copies-length` | types | low | SnowflakeClob.setString copies len characters; old driver uses len as an end index |
| `clob-set-string-overwrites` | types | low | SnowflakeClob.setString overwrites in place; old driver inserts |

## Area: auth

### MFA token caching parameter consolidated; clientRequestMfaToken removed

- ID: `mfa-token-cache-param-consolidated`
- Impact: high

### FIPS jars reject 3DES-encrypted PKCS#8 and traditional encrypted PEM private keys

- ID: `fips-rejects-3des-and-traditional-pem`
- Impact: medium

**4.x behavior.** `snowflake-jdbc-fips` decrypts 3DES-encrypted PKCS#8 keys once the application registers the
`BCFIPS` provider. Traditional encrypted PEM (`Proc-Type: 4,ENCRYPTED`) is not supported by any
old jar and fails with error 200045.

**5.x behavior.** The FIPS jars reject 3DES-encrypted PKCS#8 and traditional encrypted PEM keys from
`private_key_file`, `private_key_base64` or `private_key`. Connect fails with a message that names
the 3DES-CBC or traditional encrypted-PEM format and gives a conversion command. AES-encrypted
PKCS#8 and unencrypted keys work. The standard jars read both formats.

**What to do.** Re-encrypt the key once, for example `openssl pkcs8 -topk8 -v2 aes-256-cbc`.

### OAuth authorization-code login no longer rejects an https redirect URI, a single endpoint URL, or unset client credentials at connect

- ID: `oauth-auth-code-config-validation-deferred`
- Impact: low

**4.x behavior.** Connect fails when `oauthRedirectUri` starts with `https`, when only one of
`oauthAuthorizationUrl` / `oauthTokenRequestUrl` is set, or when `oauthClientId` or
`oauthClientSecret` is unset and the default Snowflake client does not apply. Differing
authorize and token hosts log a warning. The default `LOCAL_APPLICATION` client is used when no
credentials are set and the OAuth URLs are unset or contain `snowflakecomputing.com`.

**5.x behavior.** Only malformed or non-HTTPS URLs fail at connect. An `https` redirect URI is accepted. With a
loopback host and an explicit port the browser redirect does not complete. A single endpoint URL
is accepted and the other defaults to the account host. Unset credentials are sent as they are and the identity provider rejects them.
No host warning is logged. `LOCAL_APPLICATION` is used only when `oauthClientId` and
`oauthTokenRequestUrl` are unset, so setting the token URL to the account's own endpoint without
credentials fails.

**What to do.** Rejected configurations are now accepted at connect and may fail later in the OAuth flow. Leave
`oauthTokenRequestUrl` unset or set client credentials. The redirect does not complete because
the local callback listener serves plain HTTP. See also
`oauth-auth-code-keeps-public-client-id` and `oauth-endpoints-require-https`.

### OAUTH_CLIENT_CREDENTIALS missing-parameter error text

- ID: `oauth-client-credentials-missing-params-error`
- Impact: low

### OAuth token/authorization endpoint URLs must use HTTPS (non-loopback http rejected)

- ID: `oauth-endpoints-require-https`
- Impact: low

### An impersonation path with the OIDC workload-identity provider fails instead of being ignored

- ID: `oidc-impersonation-path-rejected`
- Impact: low

**4.x behavior.** With `authenticator=WORKLOAD_IDENTITY` and provider `OIDC`, an impersonation path is
accepted and never read; the login uses the token as-is. `AWS` and `GCP` do use the path.

**5.x behavior.** A non-empty path with provider `OIDC` fails before any network call with
`ConflictingWifParameters`, null SQLSTATE, vendor code `0`, and the message
`"workload_identity_impersonation_path is currently only supported for GCP, AWS, and
AZURE"`. `AWS` and `GCP` still accept the path.

**What to do.** An OIDC login that set an impersonation path used to connect as the unimpersonated
identity and now fails at connect. Azure's rejection of every non-empty path is `wif-azure-impersonation-single-hop`.

### workloadIdentityAwsExternalId always fails the connection instead of being sent as the STS ExternalId

- ID: `wif-aws-external-id-not-sent`
- Impact: low

**4.x behavior.** With `authenticator=WORKLOAD_IDENTITY` and `workloadIdentityProvider=AWS`,
`workloadIdentityAwsExternalId` is passed to STS `AssumeRole` as `ExternalId` on the last
hop when `SF_ENABLE_WIF_AWS_EXTERNAL_ID` is true. With that variable unset, a non-empty
value fails the connection with `WORKLOAD_IDENTITY_FLOW_ERROR` and `"Connection property
workloadIdentityAwsExternalId is not enabled"`. Under any other authenticator or provider
the property is ignored.

**5.x behavior.** With `authenticator=WORKLOAD_IDENTITY` and `workloadIdentityProvider=AWS`, a non-empty
`workloadIdentityAwsExternalId` fails the connection with `"Connection property
workloadIdentityAwsExternalId is not enabled"` whatever `SF_ENABLE_WIF_AWS_EXTERNAL_ID`
is set to, and the value is never sent. Under any other authenticator or provider a
non-empty value logs an unknown-parameter warning and the connection continues. An empty
value never fails.

**What to do.** Role chaining that needs an STS external ID cannot connect, where the old driver connects
once `SF_ENABLE_WIF_AWS_EXTERNAL_ID` is set.

### A local workload-identity connect failure reports a null SQLSTATE and vendor code 0 instead of 08000 and 200071

- ID: `wif-connect-errors-omit-sqlstate`
- Impact: low

**4.x behavior.** A client-local workload-identity connect failure throws `WORKLOAD_IDENTITY_FLOW_ERROR`
with SQLSTATE `08000` and vendor code `200071`. The cases are a missing or invalid
provider, a missing OIDC token, a malformed OIDC token, and a non-empty AWS external id
while `SF_ENABLE_WIF_AWS_EXTERNAL_ID` is unset.

**5.x behavior.** The same failures throw `SQLException` whose message names the offending setting, with
`getSQLState()` null and `getErrorCode()` `0`. A malformed token surfaces as an attestation
failure classified as an invalid parameter.

**What to do.** Code that branches on SQLSTATE `08000` or vendor code `200071` to recognize a
workload-identity misconfiguration has to match on the message instead. The AWS
external-id rejection is `wif-aws-external-id-not-sent`.

### A workload-identity setting under another authenticator fails the connection instead of being ignored

- ID: `wif-params-require-workload-identity`
- Impact: low

**4.x behavior.** `workloadIdentityProvider`, `workloadIdentityEntraResource`, and
`workloadIdentityImpersonationPath` are accepted and then ignored unless the authenticator
is `WORKLOAD_IDENTITY`. A password login that also sets `workloadIdentityProvider=AWS`
connects.

**5.x behavior.** With any other authenticator, including none, a non-empty `workload_identity_provider`,
`workload_identity_entra_resource`, `workload_identity_azure_client_id`,
`workload_identity_impersonation_path`, or `wif_host` — or
`workload_identity_aws_use_outbound_token` set true — fails before any network call with
`ConflictingWifParameters`, null SQLSTATE, and vendor code `0`. The message names the
setting and states that the authenticator was not `WORKLOAD_IDENTITY`.

**What to do.** A login that carried leftover workload-identity settings alongside another authenticator
used to connect and now fails at connect, so such a configuration has to drop the unused
settings. The AWS external-id check is a separate property.

## Area: config

### An auto-configuration profile resolves from config.toml and validates strictly, and six JDBC-only option spellings stop applying

- ID: `auto-configuration-shared-profiles`
- Impact: medium

**4.x behavior.** Profiles are read only from `connections.toml`. The exact, case-sensitive `connectionName`
URL key overrides `SNOWFLAKE_DEFAULT_CONNECTION_NAME`, then falls back to `default`.
Auto URL queries are parsed loosely, and duplicate aliases in JDBC `Properties` are rejected
even when their values agree. A missing profile reports
`The Connection <name> not found in connections.toml file.` with no SQLState and vendor code
zero.

**5.x behavior.** Profiles can also come from `[connections.<name>]` in `config.toml`, with
`connections.toml` taking precedence. JDBC `Properties` override URL options and selectors;
`connectionName` and `connection_name` are matched case-insensitively. Selection then falls
back through `SNOWFLAKE_DEFAULT_CONNECTION_NAME`, `config.toml`'s
`default_connection_name`, and `default`.
A direct `url` entry in JDBC `Properties` supplies the auto URL when the public JDBC URL
argument is blank; inherited `Properties` defaults do not.

Auto URL queries and selector types are validated strictly. Malformed queries, fragments,
duplicate aliases, and non-string JDBC `Properties` selectors report
`INVALID_PARAMETER_VALUE`. `Driver.getPropertyInfo` uses the same fail-closed auto URL parse
as `connect` instead of reporting `INVALID_CONNECT_STRING`. Equal alias values in JDBC
`Properties` are accepted. A missing profile keeps the old driver's message but reports
SQLState `22023` and vendor code `200047`.

Six profile option spellings no longer apply: `disableQueryContextCache`,
`private_key_pwd`, `PRIVATE_KEY_PWD`, `PRIVATE_KEY_BASE64`, `wifHost`, and
`workloadIdentityHost`. `disable_query_context_cache`, `PRIVATE_KEY_FILE_PWD`, and
`workload_identity_host` still apply. There is no default token file at
`/snowflake/session/token`, and `SKIP_TOKEN_FILE_PERMISSIONS_VERIFICATION` is not read.
`SNOWFLAKE_HOME` is used only when that directory exists; otherwise the platform config
directory is used.

**What to do.** A profile written with the documented option names still connects. A profile relying on
one of the six dropped spellings silently loses that setting, a deployment relying on the
default token path or on a non-existent `SNOWFLAKE_HOME` has to supply them explicitly,
and code matching on `INVALID_CONNECT_STRING` from `getPropertyInfo` has to accept
`INVALID_PARAMETER_VALUE`. The missing-profile message is unchanged but now carries a
SQLSTATE and vendor code, so it can be classified rather than string-matched.

### Nine DataSource setters present on the old driver do not exist on the new driver

- ID: `datasource-trimmed-setters`
- Impact: medium

**4.x behavior.** `SnowflakeBasicDataSource` and `SnowflakeConnectionPoolDataSource` declare
`setNetworkTimeout`, `setEnablePutGet`, `setClientConfigFile`,
`setDisableGcsDefaultCredentials`, `setStringsQuotedForColumnDef`,
`setEnableClientRequestMfaToken`, `setEnableClientStoreTemporaryCredential`,
`setOcspFailOpen`, and `setHttpHeadersCustomizers`.

**5.x behavior.** Those nine setters are absent: a call to one does not compile, and reflection reports no such
method. `setEnableClientStoreTemporaryCredential` is present under the name
`setClientStoreTemporaryCredential`. Every setter the new driver declares is applied at
connect time; none is a silent no-op.

**What to do.** Callers must drop or rename these calls. `enablePutGet` and `STRINGS_QUOTED_FOR_COLUMN_DEF`
are still settable as connection properties, so that configuration survives the move.
`setEnableClientRequestMfaToken` is `mfa-token-cache-param-consolidated`, `setOcspFailOpen` is `ocsp-not-supported`, and
`setHttpHeadersCustomizers` is `http-headers-customizer-not-ported`.

### Easy Logging (sf_client_config.json) is not supported

- ID: `easy-logging-not-supported`
- Impact: medium

**4.x behavior.** On connect, the driver reads `sf_client_config.json` from `client_config_file`,
`SF_CLIENT_CONFIG_FILE`, the JAR directory or the home directory, and, when the JDK logger is used
and `java.util.logging.config.file` is unset, applies its log level and path. A missing or
invalid file named by `client_config_file` or `SF_CLIENT_CONFIG_FILE`, or an invalid file at a
default location, fails the connection with error 200001.

**5.x behavior.** No Easy Logging file is read. `SF_CLIENT_CONFIG_FILE` and default file locations are ignored
silently. `client_config_file` is accepted but ignored, with an `Unknown parameter` warning.

**What to do.** To capture logs, set `SNOWFLAKE_TROUBLESHOOTING_ENABLED=true` and
`SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH`, use the `TRACING` property or
`-Djava.util.logging.config.file`, or switch to SLF4J. The removed `setClientConfigFile`
DataSource setter is `datasource-trimmed-setters`.

### FIPS jars neither bring nor use BouncyCastle FIPS

- ID: `fips-no-bouncycastle-jvm-provider`
- Impact: medium

**4.x behavior.** `snowflake-jdbc-fips` uses the JVM's crypto and TLS and pulls in `bc-fips` at runtime. The
application registers `BCFIPS`, typically with approved-only mode and `jdk.tls.*` properties.

**5.x behavior.** The FIPS jars do crypto and TLS in the bundled FIPS native library with no BouncyCastle
dependency. Registering `BCFIPS`, approved-only mode and JVM TLS properties have no effect.
`SnowflakeDriver.getFipsStatus().isFips()` reports whether the native is the FIPS build running in FIPS mode.

**What to do.** Migrating is a Maven coordinate change plus a `getFipsStatus()` check. Applications that use
BouncyCastle FIPS themselves must declare `bc-fips`.

### DataSource.getProperties() returns a copy instead of the live map

- ID: `datasource-get-properties-returns-copy`
- Impact: low

**4.x behavior.** `getProperties()` returns the DataSource's own map, so editing it changes later
connections. `getConnection(user, password)` writes both into that map, and a later
`getProperties()` reads the password back. A no-argument `getConnection()` uses the
DataSource's own user and password fields, not those leftover entries.

**5.x behavior.** `getProperties()` returns a copy, so editing it leaves the DataSource unchanged. A user
and password passed to `getConnection(user, password)` apply to that call only and do not
appear in a later `getProperties()`.

**What to do.** Code that configured a DataSource by mutating the returned map has to call the setters
instead, and a password passed per call no longer stays readable on the DataSource.

### SnowflakeDriver.EMPTY_PROPERTIES is read-only

- ID: `empty-properties-read-only`
- Impact: low

**4.x behavior.** `SnowflakeDriver.EMPTY_PROPERTIES` is a mutable `Properties` instance.

**5.x behavior.** `SnowflakeDriver.EMPTY_PROPERTIES` is always empty; every `Properties` mutator (`put`,
`setProperty`, `putAll`, `remove`, `clear`, ...), including on a `clone()`,
throws `UnsupportedOperationException`.

**What to do.** Passing it to `connect` is unaffected. Copy it into a new `Properties` before adding entries.

### FIPS jars do not run on musl Linux (Alpine)

- ID: `fips-linux-jars-glibc-only`
- Impact: low

**4.x behavior.** `snowflake-jdbc-fips` runs on any Linux JVM, including Alpine/musl.

**5.x behavior.** The FIPS jars carry only glibc natives (glibc 2.28 or later). On a host detected as musl, connect fails with error
200900 (SQLSTATE `08001`). The standard jars carry both.

**What to do.** Alpine users who need FIPS move to a glibc-based image.

### HttpHeadersCustomizer and its DataSource setter do not exist on the new driver

- ID: `http-headers-customizer-not-ported`
- Impact: low

**4.x behavior.** `SnowflakeDataSource.setHttpHeadersCustomizers` takes a list of `HttpHeadersCustomizer`
objects — Java instances, not a connection-string property. The callbacks run on REST
requests and on result and cloud-storage downloads, and can rebuild headers on retry.

**5.x behavior.** Neither the `HttpHeadersCustomizer` interface nor the setter exists, and there is no
substitute. A customizer cannot be registered and silently ignored.

**What to do.** Code that registers its own HTTP headers on the DataSource does not compile against the
new driver; callers that never set a customizer are unaffected.

### maxHttpRetries counts total attempts, defaults to 6, and no longer treats 0 as unlimited

- ID: `max-http-retries-maps-to-retry-max-attempts`
- Impact: low

**4.x behavior.** `maxHttpRetries` (default 7) is the number of retries after the first attempt. `0` or a negative
value removes the count limit.

**5.x behavior.** `maxHttpRetries` (default 6) is the total number of attempts; `1` means no retry. `0` or a
negative value is ignored and the default applies. It applies to all requests except PUT/GET,
which use `putGetMaxRetries`, and logout.

**What to do.** `maxHttpRetries=N` gave N+1 attempts and now gives N, so set N+1 to match an old setting. There is
no unlimited setting.

### getPropertyInfo rejects a non-string proxy_host or proxy_port instead of passing it through

- ID: `property-info-validates-proxy-alias-types`
- Impact: low

**4.x behavior.** `proxy_host` and `proxy_port` are unrecognized, so `getPropertyInfo` does not type-check
them. `proxyHost` and `proxyPort` reject a non-string value with SQLSTATE `22023` and
vendor code `200033`.

**5.x behavior.** `getPropertyInfo` rejects a non-string `proxy_host`, `proxy_port`, `proxyHost`, or
`proxyPort` with the same SQLSTATE `22023` and vendor code `200033`. `connect` applies no
such check, so an integer `proxy_port` still connects.

**What to do.** Only a `Properties.put` of a non-`String` reaches this, because a URL query value is
always a string; such code sees `getPropertyInfo` throw where it used to succeed. The
camelCase spellings already behaved this way.

### Millisecond timeout properties apply in whole seconds

- ID: `timeout-properties-whole-seconds`
- Impact: low

**4.x behavior.** HTTP_CLIENT_CONNECTION_TIMEOUT and HTTP_CLIENT_SOCKET_TIMEOUT are milliseconds.
networkTimeout is the retry budget for transient failures, including query
requests, in milliseconds divided down to seconds.

**5.x behavior.** The three properties take milliseconds and apply in whole seconds, rounded up, so a
positive value below 1000 ms becomes 1 second. networkTimeout does not bound retries
of query requests.

**What to do.** The properties are JDBC-scoped aliases for connect_timeout, retry_timeout, and
request_timeout, and the JDBC wrapper converts milliseconds to seconds. request_timeout
covers non-query requests only. retry_timeout is a per-attempt wall clock (entry 77).

## Area: connection

### OCSP revocation checking and setOcspFailOpen do not exist on the new driver

- ID: `ocsp-not-supported`
- Impact: medium

**4.x behavior.** OCSP is off until `ocspFailOpen` is set, where true is fail-open and false is fail-closed;
`disableOCSPChecks=true` and `insecureMode=true` keep it off even then.
`setOcspFailOpen` stores the property. CRL is a separate setting and is off by default.

**5.x behavior.** There is no OCSP checking and no `setOcspFailOpen`. Certificate revocation runs only when
`crl_check_mode` is `ENABLED` or `ADVISORY`. An `ocspFailOpen` property is accepted but is
not a TLS setting; it is forwarded as a login session parameter.

**What to do.** A connection that never opted into OCSP loses no revocation check, and CRL covers the
opt-in case. A caller that set `ocspFailOpen=false` to get fail-closed revocation connects
where the old driver would reject the certificate, so such a caller has to move to
`crl_check_mode`.

### Connection.getNetworkTimeout() returns 0 instead of the value passed to setNetworkTimeout

- ID: `get-network-timeout-returns-zero`
- Impact: low

**4.x behavior.** `setNetworkTimeout` stores the millisecond value on the connection and `getNetworkTimeout`
returns it, on a pooled logical connection as well. The stored value does not change any
HTTP timeout.

**5.x behavior.** `setNetworkTimeout` returns without storing anything and `getNetworkTimeout` returns `0`,
on a pooled logical connection as well.

**What to do.** Code that reads back its own `setNetworkTimeout` value gets `0`. Neither driver applies the
value to requests, so no timeout changes. The separate `networkTimeout` connection property
is `timeout-properties-whole-seconds` and per-attempt HTTP timing is `http-attempt-wall-clock-timeout`.

### HTTP_CLIENT_SOCKET_TIMEOUT limits each request attempt's total time instead of the wait between packets

- ID: `http-attempt-wall-clock-timeout`
- Impact: low

**4.x behavior.** `HTTP_CLIENT_SOCKET_TIMEOUT` (default 300000 ms) limits the wait for the next packet, so a request
can run past 300 seconds while data keeps arriving.

**5.x behavior.** `HTTP_CLIENT_SOCKET_TIMEOUT` (alias of `retry_timeout`, default 300 seconds, `0` for no limit)
limits the total time of each login, query and other REST request attempt. Result-chunk
downloads instead retry after no data arrives for `chunkDownloadReadTimeout` seconds, else an
explicit `HTTP_CLIENT_SOCKET_TIMEOUT`, else 30 seconds.

**What to do.** A login or query attempt longer than the timeout fails, and is retried when the request is
retryable. A stalled chunk is retried after 30 seconds instead of 300; setting
`HTTP_CLIENT_SOCKET_TIMEOUT` restores the old wait. The millisecond-to-second conversion is
`timeout-properties-whole-seconds`.

### The JVM SOCKS system properties do not route the new driver's connections

- ID: `jvm-socks-properties-ignored`
- Impact: low

**4.x behavior.** With `disableSocksProxy` unset or false, `-DsocksProxyHost` and `-DsocksProxyPort` apply to
the driver's HTTP sockets. `disableSocksProxy=true` (or `on`) opens those sockets with no
SOCKS proxy.

**5.x behavior.** `-DsocksProxyHost` and `-DsocksProxyPort` have no effect, and `disableSocksProxy` is
accepted without changing routing. `useProxy`, `proxyHost`, and `proxyPort` configure an
HTTP or HTTPS proxy, and the JVM's `http.proxyHost` and `https.proxyHost` apply only when
`-Dhttp.useProxy=true`.

**What to do.** A deployment that reached Snowflake only through a SOCKS proxy cannot connect until it is
pointed at an HTTP or HTTPS proxy; the HTTP proxy properties are not a substitute for a
proxy that speaks SOCKS alone.

### A nonProxyHosts domain entry bypasses the apex and its subdomains instead of matching as a Java glob

- ID: `non-proxy-hosts-matches-subdomains`
- Impact: low

**4.x behavior.** `*.foo.com` bypasses subdomains but not `foo.com`; `foo.com` bypasses that host alone;
`.foo.com` bypasses only the literal host `.foo.com`. `*` bypasses every host, IP addresses
included. `192.168.*` and `10.*` are prefix globs, `10.0.0.0/8` matches no real host, and
`foo.*.com` and `*foo.com` treat `*` as a wildcard. Matching is case-insensitive.

**5.x behavior.** `*.foo.com`, `foo.com`, and `.foo.com` all bypass that host and every subdomain. `*`
bypasses domains but not IP addresses. `192.168.*` and `10.*` are not IP patterns, so those
addresses stay on the proxy, while `10.0.0.0/8` is a CIDR whose subnet bypasses.
`foo.*.com` and `*foo.com` match almost nothing. Matching is case-sensitive.
`notfoo.com` does not match `foo.com` on either driver.

**What to do.** A domain entry now covers more hosts than it did, while a bare `*` and the IP prefix globs
cover fewer — a deployment relying on `192.168.*` or on `*.foo.com` excluding the apex has
to rewrite the entry. `*.snowflakecomputing.com` still bypasses the account hosts.

### submitTelemetry(null) throws SnowflakeSQLException instead of IllegalArgumentException

- ID: `submit-telemetry-null-throws-sqlexception`
- Impact: low

**4.x behavior.** `SnowflakeConnection.submitTelemetry(null)` throws `IllegalArgumentException`.

**5.x behavior.** It throws `SnowflakeSQLException` ("jsonPayload must not be null"), with no SQLSTATE and vendor
code `0`.

**What to do.** A `catch (IllegalArgumentException)` no longer matches; `catch (SQLException)` does.

## Area: errors

### Many snowflake-jdbc error codes are never raised

- ID: `error-codes-not-raised`
- Impact: medium

**4.x behavior.** Failures in login, connection properties, PUT/GET, server responses, interrupts and result
handling throw dedicated `ErrorCode`s, for example `CONNECTION_ERROR`,
`MISSING_CONNECTION_PROPERTY`, `FILE_IS_DIRECTORY`, `BAD_RESPONSE`, `INTERRUPTED` (SQLSTATE
`57014`), `STATEMENT_ALREADY_RUNNING_QUERY`, `MAX_RESULT_LIMIT_EXCEEDED` and `NO_VALID_DATA`.

**5.x behavior.** The constants exist but those failures do not raise them. Login, connection-property and
response failures have vendor code `0` and no SQLSTATE unless Snowflake or the core sets one
(for example `HYT00` for timeouts); a login Snowflake rejects still reports `08001`. A missing
`user` or `password` raises `MISSING_USERNAME` or `MISSING_PASSWORD`. PUT/GET I/O failures raise
`FILE_OPERATION_UPLOAD_ERROR`, `FILE_OPERATION_DOWNLOAD_ERROR` or `IO_ERROR`.
`Thread.interrupt()` does not end a result wait, a second execution on a running statement waits
and runs, and truncated results, client-side sorting and structured-type accessors are not
supported.

**What to do.** Code that matches on the vendor codes above no longer matches. A failure that still occurs is
reported with the underlying message. Truncated results, malformed multi-statement metadata and
a second execution on a running statement succeed.

### Closed-statement and value-conversion errors carry no SQLSTATE where snowflake-jdbc reports 0A000

- ID: `closed-statement-and-value-conversion-errors-carry-no-sqlstate`
- Impact: low

**4.x behavior.** `STATEMENT_CLOSED` (200024) and `INVALID_VALUE_CONVERT` (200038) have SQLSTATE `0A000`.

**5.x behavior.** Both keep their vendor codes and messages, but the SQLSTATE is null. Other
constants that carry `0A000`, such as `RESULTSET_ALREADY_CLOSED`, keep it.

**What to do.** Connection pools such as HikariCP evict a connection on `0A000` ("feature not supported"), which
fits neither error. Match on vendor code 200024 or 200038 instead.

### getPropertyInfo on a malformed connection string omits the URL from the error message

- ID: `malformed-connection-string-redacted`
- Impact: low

**4.x behavior.** `Driver.getPropertyInfo` throws with `"Invalid Connect String:"` followed by the full JDBC
URL. `Driver.connect` uses the shorter sentence.

**5.x behavior.** `Driver.getPropertyInfo` reports `"Connection string is invalid. Unable to parse."` with no
URL. SQLSTATE `08000` and vendor code `200059` are unchanged.

**What to do.** A tool that displays this exception, such as a connection dialog, shows different text and
no longer shows the URL. Code matching on the old sentence has to change; `connect`
already produced the shorter one.

### SnowflakeSQLException message for a vendor code without an ErrorCode is the code instead of !<code>!

- ID: `unmatched-vendor-code-renders-bare-code`
- Impact: low

**4.x behavior.** A `SnowflakeSQLException` built with a vendor code that has no bundle message gets the message
`!<code>!` and drops parameters; `200057` has a bundle message but no `ErrorCode`. The bundle
name is public as `ErrorCode.errorMessageResource`.

**5.x behavior.** The message is the vendor code, or `<code>: [params]` when parameters are given; for
`INVALID_PROXY_PROPERTIES` and `INVALID_OKTA_USERNAME`, which have no template, `<code>` is the
constant name. There is no message bundle and no `ErrorCode.errorMessageResource`.

**What to do.** Only exceptions that application code builds itself are affected. Code that references
`ErrorCode.errorMessageResource` no longer compiles.

## Area: put-get

### A GET-downloaded file is mode 0600 on Unix instead of following the process umask

- ID: `get-files-owner-only-permissions`
- Impact: low

**4.x behavior.** On Unix a downloaded file keeps whatever mode the process umask produces — `0644` under a
common umask of `022`, `0600` under `077`. `ownerOnlyStageFilePermissionsEnabled` defaults
to false and makes the file owner-only when set true. Windows is unaffected.

**5.x behavior.** On Unix a downloaded file is mode `0600`, unless `unsafe_file_write` is true, which
restores the process umask. Windows is unaffected.

**What to do.** A second local account or a group that could read downloaded stage files loses access
unless the deployment sets `unsafe_file_write`.

### PUT canonicalizes a literal source path, so a named symlink is staged under its target's name

- ID: `put-canonicalizes-relative-paths`
- Impact: low

**4.x behavior.** A source path with no glob character is joined to the working directory and kept as
written, so `..` and a symlink survive into the reported path and `link.csv` pointing at
`real.csv` is staged as `link.csv`. A glob match is canonicalized.

**5.x behavior.** Every matched path is canonicalized, including a literal one: `link.csv` pointing at
`real.csv` is staged as `real.csv`, and a `..` in the path is collapsed in the reported
path. A glob match is canonicalized as before.

**What to do.** The stage object name changes only when a symlink's target has a different final component
than the link, so ordinary files and wildcard uploads keep the name they had. Code that
expected the link's own name to appear on the stage has to change.

### PUT/GET size columns report BIGINT instead of DECIMAL

- ID: `size-columns-report-bigint`
- Impact: low

**4.x behavior.** PUT `source_size` and `target_size`, and GET `size`, are `DECIMAL` with precision 10,
scale 0, and display size 12, and `getObject()` returns `BigDecimal`. The session flag
`JDBC_TREAT_DECIMAL_AS_INT` does not affect these columns. `status` and `message` are
`VARCHAR` with declared length 20480.

**5.x behavior.** Under the default `JDBC_TREAT_DECIMAL_AS_INT=true` those columns are `BIGINT`, type name
`NUMBER`, precision 64, display size 65, and `getObject()` returns `Long`. Setting the flag
false reports `DECIMAL`, and `getObject()` stays `Long` unless
`JDBC_ARROW_TREAT_DECIMAL_AS_INT` is also false. `getLong`, `getString`, and
`getBigDecimal` return the same integer either way. `status` and `message` are `VARCHAR`
with declared length 10000.

**What to do.** Code that casts `getObject()` on a size column to `BigDecimal` throws `ClassCastException`;
reading through `getLong`, `getString`, or `getBigDecimal` is unaffected. The PUT/GET test
asserts the type per driver.

### Unset putGetMaxRetries retries 6 times

- ID: `unset-put-get-max-retries-retries-6-times`
- Impact: low

**4.x behavior.** When putGetMaxRetries is absent, PUT and GET retry 25 times. A zero or
negative value is kept.

**5.x behavior.** When put_get_max_attempts is absent, zero, or negative, PUT and GET
retry 6 times. A positive value such as 101 is used as given.

**What to do.** A transfer that is not given a retry count stops sooner. Setting a
positive count still uses that count. The claimed upper clamp is
entry 62.

## Area: query

### getBatchQueryIDs positional alignment with updateCounts

- ID: `batch-query-ids-align-with-update-counts`
- Impact: high

### Statement.executeBatch update-count int overflow

- ID: `execute-batch-update-count-overflow`
- Impact: high

### A failed array-bind executeBatch throws BatchUpdateException instead of SnowflakeSQLException

- ID: `array-bind-batch-throws-batch-update-exception`
- Impact: medium

**4.x behavior.** A failed array-bind (single-RPC) `executeBatch()` INSERT throws `SnowflakeSQLException`.

**5.x behavior.** The same failure throws `BatchUpdateException` with unchanged SQLSTATE and vendor code,
reporting every submitted array-bind row as `EXECUTE_FAILED` (`-3`). Per-row
`Statement.executeBatch` and non-array-bind prepared batches throw `BatchUpdateException`
on both drivers.

**What to do.** Code that catches `SQLException` still handles the failure; code that catches only
`SnowflakeSQLException` no longer does and has to broaden its catch.

### executeBatch clears getUpdateCount on return

- ID: `execute-batch-clears-update-count`
- Impact: medium

### addBatch rejects rows with missing placeholder values

- ID: `add-batch-rejects-missing-parameters`
- Impact: low

### Statement.getQueryID() after a synchronous multistatement returns the parent query ID instead of the first child's

- ID: `multistatement-query-id-is-parent`
- Impact: low

**4.x behavior.** After a successful synchronous multistatement `execute()`, `getQueryID()` returns the first
child's query id, and `getMoreResults()` does not change it. For an async query that has
already finished, `getQueryID()` returns the first child's id.

**5.x behavior.** `getQueryID()` returns the parent query id, and `getMoreResults()` does not change it. For an
async query that has already finished, it stays on the submit id.

**What to do.** A single-statement `execute()` returns the same id on both drivers, as does an async query
that is still running (the parent id). A caller that feeds `getQueryID()` to
`getChildQueryIds()` gets the children of the whole call on the new driver and one id on the
old driver, which is why `shouldReturnChildQueryIdsForMultistatementQuery` is
`@SkipOldDriver("`multistatement-query-id-is-parent`")`; `getChildQueryIds` itself agrees given the same query id.

### Statement query timeout cancellation errors

- ID: `statement-query-timeout`
- Impact: low

**4.x behavior.** When a statement reaches the timeout set by setQueryTimeout(N), the old
driver reports server cancellation with vendor code 604 and SQLSTATE 57014,
or client cancellation with vendor code 200005 (QUERY_CANCELED) and
SQLSTATE 57014.

**5.x behavior.** With setQueryTimeout(N), the new driver reports Snowflake's statement
timeout with vendor code 630 and SQLSTATE 57014. If no answer arrives by
the client deadline, it sends an abort and throws a SQLException with
vendor code 0 and SQLSTATE HYT00. The client budget is N + 60 seconds,
capped by a smaller connection queryTimeout.

**What to do.** The old driver starts a client timer that cancels the query. The new
driver sends STATEMENT_TIMEOUT_IN_SECONDS=N so Snowflake enforces the
statement timeout, and bounds the wait for a response on the client.

### getUpdateCount() after executeQuery returns -1 instead of the previous statement's count

- ID: `update-count-after-result-set-query`
- Impact: low

**4.x behavior.** `executeQuery` leaves the previous statement's update count in place: after `CREATE TABLE`
then `PUT`, `getUpdateCount()` is still `0`, and after `COPY` then `GET` it is still `2`.
An `execute()` that returns a result set sets the count to `-1`. `executeUpdate` of a
`SELECT` is rejected.

**5.x behavior.** `getUpdateCount()` returns `-1` after `executeQuery` of any result-set statement, including
`SELECT`, `PUT`, `GET`, and `REMOVE`. `executeUpdate` of a `SELECT` is rejected.

**What to do.** Code that read the count after a query gets `-1` rather than a number that belonged to an
earlier command.

## Area: types

### JDBC_ARROW_TREAT_DECIMAL_AS_INT changes JSON results instead of applying to Arrow results only

- ID: `arrow-treat-decimal-as-int-applies-to-json`
- Impact: low

**4.x behavior.** With `JDBC_QUERY_RESULT_FORMAT=JSON`, `JDBC_TREAT_DECIMAL_AS_INT=false`, and
`JDBC_ARROW_TREAT_DECIMAL_AS_INT=true`, `getObject()` on a scale-0 number returns
`BigDecimal`; the Arrow flag reaches Arrow results only. Metadata follows
`JDBC_TREAT_DECIMAL_AS_INT`.

**5.x behavior.** The same settings make `getObject()` return `Long` for a scale-0 `FIXED` value, while any
other scale stays `BigDecimal`. Metadata still follows `JDBC_TREAT_DECIMAL_AS_INT`, so the
SQL type can be `DECIMAL` while `getObject()` returns `Long`. Both flags false yields
`BigDecimal`.

**What to do.** Both flags default to true, so only a connection that turns `JDBC_TREAT_DECIMAL_AS_INT`
off and requests JSON results sees this; such code can get `Long` where it expected
`BigDecimal` from a column its own metadata calls `DECIMAL`. The new driver converts JSON
results to Arrow, which is what brings the Arrow flag into play.

### SnowflakeClob.free invalidates the handle; old driver keeps it usable

- ID: `clob-free-invalidates-handle`
- Impact: low

### SnowflakeClob.position searches forward; old driver searches backward

- ID: `clob-position-searches-forward`
- Impact: low

### SnowflakeClob.setAsciiStream writes characters; old driver writes decimal text

- ID: `clob-set-ascii-stream-writes-characters`
- Impact: low

### SnowflakeClob.setString copies len characters; old driver uses len as an end index

- ID: `clob-set-string-copies-length`
- Impact: low

### SnowflakeClob.setString overwrites in place; old driver inserts

- ID: `clob-set-string-overwrites`
- Impact: low
