# Connecting

A connection is configured with a connection string of `key=value` pairs separated by `;`.
`SnowflakeDbConnectionStringBuilder` builds and parses connection strings:

```csharp
var builder = new SnowflakeDbConnectionStringBuilder
{
    ["account"] = "myaccount",
    ["user"] = "myuser",
    ["password"] = "mypassword",
    ["warehouse"] = "mywarehouse",
};
using var connection = new SnowflakeDbConnection(builder.ConnectionString);
connection.Open();
```

## How parameters are read

- Keys are matched case-insensitively.
- A key set more than once keeps its last value, and the driver logs an error naming the key.
- Setting a key or `ConnectionString` on the builder normalizes some values but does not check them.
  Opening a connection checks them.
- Surrounding whitespace is removed from boolean values when they are set. Text values, such as
  passwords, are used exactly as written.
- Defaults for parameters you do not set, or set to an empty value, are applied when the connection
  opens; the builder does not show them. No default is applied when the connection reads
  `connections.toml`, so the values in the profile are used as written.
- `DB`, `SCHEMA`, `WAREHOUSE` and `ROLE` keep the double quotes written around them, so
  `DB="MyDb"` selects the case-sensitive database `MyDb`. Inside quotes, `""` stands for one `"`.
- A parameter can also be set under the shared core's name for it, listed under
  [Accepted names](#connection-properties-reference), for example `proxy_host` for `PROXYHOST`.
  Setting one parameter under two of its names fails with 270008.
- A key the driver does not recognize is logged as a warning and sent to Snowflake at login as a
  session parameter, with the key upper-cased. Check the spelling of driver options: a misspelled
  option is sent to the server.
- When the connection string is empty, or sets only keys the driver does not send to Snowflake, the
  driver uses the default profile of `connections.toml` (see [connections.toml](#connectionstoml)).

## connections.toml

When the connection string is empty, the connection reads its parameters from a profile of
`connections.toml`. The file is in the folder named by `SNOWFLAKE_HOME`, and the profile is the
one named by `SNOWFLAKE_DEFAULT_CONNECTION_NAME` (see [Environment variables](#environment-variables)).
The profile is also read when the connection string sets only the settings the .NET driver reads
itself (`MAXPOOLSIZE`, `MINPOOLSIZE`, `CHANGEDSESSION`, `WAITINGFORIDLESESSIONTIMEOUT`,
`EXPIRATIONTIMEOUT`, `POOLINGENABLED`, `CONNECTION_TIMEOUT`, `RETRY_TIMEOUT`, `MAXHTTPRETRIES`,
`DISABLERETRY`, `BROWSER_RESPONSE_TIMEOUT`, `DISABLE_CONSOLE_LOGIN`, `USEPROXY`, `NONPROXYHOSTS`,
`ALLOW_NUMBER_OVERFLOW_AS_STRING`);
those settings still apply. A connection string that sets any other key, including `PROXYHOST`,
`PROXYPORT`, `PROXYUSER` and `PROXYPASSWORD`, ignores the file, and keys missing from it are not
filled from the profile.

```toml
[default]
account = "myaccount"
user = "myuser"
password = "mypassword"
database = "mydb"
warehouse = "mywarehouse"
```

A profile is not read like a connection string:

- Keys are the shared core's parameter names, for example `database`, `protocol`,
  `private_key_password`, `proxy_host`, `proxy_port`, `proxy_user`, `proxy_password`, `no_proxy`,
  `workload_identity_impersonation_path` and `wif_host`. The spellings the Snowflake Python
  connector accepts in a profile also work. .NET connection string keys such as `DB`, `SCHEME`,
  `PRIVATE_KEY_PWD` or `PROXYHOST` are not recognized.
- A key the driver does not recognize is ignored. It is not sent to Snowflake.
- The settings the .NET driver reads itself cannot be set from a profile; they keep their
  defaults unless the connection string sets them: `MAXPOOLSIZE`, `MINPOOLSIZE`, `CHANGEDSESSION`, `WAITINGFORIDLESESSIONTIMEOUT`,
  `EXPIRATIONTIMEOUT`, `POOLINGENABLED`, `CONNECTION_TIMEOUT`, `RETRY_TIMEOUT` and
  `ALLOW_NUMBER_OVERFLOW_AS_STRING`.
- Values are used as written. The defaults, quoting and checks described in
  [How parameters are read](#how-parameters-are-read) do not apply.
- After `Open`, `ConnectionString` does not show the profile's values.

The previous .NET driver read a profile as a connection string; see
[`toml-profile-keys-use-core-names`](../behavior_differences/connection/toml-profile-keys-use-core-names.yaml)
and [`toml-connection-not-found-error-code`](../behavior_differences/connection/toml-connection-not-found-error-code.yaml).

## Errors

| Error code | Meaning |
|---|---|
| 270006 `MISSING_CONNECTION_PROPERTY` | A required parameter is missing. |
| 270008 `INVALID_CONNECTION_STRING` | The connection string is malformed, sets a parameter under two of its names, or a value is invalid. |
| 270011 `UNKNOWN_AUTHENTICATOR` | `AUTHENTICATOR` names no known authenticator. |
| 270052 `JWT_ERROR_READING_PK` | The private key, or the private key file, cannot be read. |
| 270055 `INVALID_CONNECTION_PARAMETER_VALUE` | `APPLICATION` does not match the allowed pattern. |
| 270057 `BROWSER_RESPONSE_TIMEOUT` | The browser did not answer within `BROWSER_RESPONSE_TIMEOUT`. |

## Connection Properties Reference

Each row lists every accepted name. A parameter that behaves differently from the previous .NET
driver links its behavior difference.

| Connection Property | Accepted names | Required | Comment | Behavior difference |
|---|---|---|---|---|
| ACCOUNT | `ACCOUNT` | 🔴 Required | Required even when `HOST` is set. An account with a region, such as `myaccount.us-east-1`, logs in as `myaccount`, and when `HOST` is not set connects to `myaccount.us-east-1.snowflakecomputing.com`. | [account-allowed-characters](../behavior_differences/connection/account-allowed-characters.yaml) |
| HOST | `HOST` | 🟢 Optional | Built from `ACCOUNT` when not set or empty. Underscores in the part matching `ACCOUNT` are replaced by `-` unless `ALLOWUNDERSCORESINHOST` is `true`. | [explicit-host-underscores-replaced](../behavior_differences/connection/explicit-host-underscores-replaced.yaml) |
| ALLOWUNDERSCORESINHOST | `ALLOWUNDERSCORESINHOST`, `preserve_underscores_in_hostname` | 🟢 Optional | Default `false`. A value other than `true` or `false` is ignored with a warning. | |
| SCHEME | `SCHEME`, `protocol` | 🟢 Optional | Default `https`. Any other value logs a warning. | |
| PORT | `PORT` | 🟢 Optional | Default `443`. | |
| CONNECTION_NAME | `CONNECTION_NAME` | 🟢 Optional | The `connections.toml` profile the connection is read from. | [crl-environment-variables-override-connection-profile](../behavior_differences/connection/crl-environment-variables-override-connection-profile.yaml) |
| USER | `USER` | ⚠️ Depends on `AUTHENTICATOR` | | [external-browser-requires-user](../behavior_differences/connection/external-browser-requires-user.yaml) |
| PASSWORD | `PASSWORD` | ⚠️ Depends on `AUTHENTICATOR` | | |
| DB | `DB`, `database` | 🟢 Optional | | |
| SCHEMA, WAREHOUSE, ROLE | `SCHEMA`, `WAREHOUSE`, `ROLE` | 🟢 Optional | | |
| SECONDARY_ROLES | `SECONDARY_ROLES` | 🟢 Optional | Sent upper-cased. | |
| APPLICATION | `APPLICATION` | 🟢 Optional | Default: the name of the running process. A letter followed by 1 to 50 letters, digits, `.`, `-` or `_`; otherwise Open fails with 270055. | [empty-application-sends-process-name](../behavior_differences/connection/empty-application-sends-process-name.yaml) |
| VALIDATE_DEFAULT_PARAMETERS | `VALIDATE_DEFAULT_PARAMETERS` | 🟢 Optional | Default `true`. A value other than `true` or `false` is ignored with a warning. | |
| QUERY_TAG | `QUERY_TAG` | 🟢 Optional | | |
| AUTHENTICATOR | `AUTHENTICATOR` | 🟢 Optional | Unset selects `snowflake` when `PASSWORD` is set. Without a password it selects `snowflake_jwt` when `PRIVATE_KEY_FILE` or `PRIVATE_KEY` is set, `snowflake` otherwise. An unknown value fails Open with 270011. | [authenticator-accepts-more-values](../behavior_differences/connection/authenticator-accepts-more-values.yaml), [key-pair-authenticator-inferred](../behavior_differences/auth/key-pair-authenticator-inferred.yaml) |
| PRIVATE_KEY_FILE | `PRIVATE_KEY_FILE` | 🟢 Optional | When `PRIVATE_KEY` is also set, the key is read from the file and `PRIVATE_KEY` is ignored with a warning. | [private-key-file-permissions-checked](../behavior_differences/connection/private-key-file-permissions-checked.yaml) |
| PRIVATE_KEY | `PRIVATE_KEY` | 🟢 Optional | | [private-key-accepts-base64](../behavior_differences/connection/private-key-accepts-base64.yaml) |
| PRIVATE_KEY_PWD | `PRIVATE_KEY_PWD`, `private_key_password` | 🟢 Optional | | |
| TOKEN | `TOKEN` | ⚠️ Depends on `AUTHENTICATOR` | | |
| PASSCODE | `PASSCODE` | 🟢 Optional | | |
| PASSCODEINPASSWORD | `PASSCODEINPASSWORD` | 🟢 Optional | Default `false`. | [passcode-in-password-split-before-sending](../behavior_differences/connection/passcode-in-password-split-before-sending.yaml) |
| CLIENT_STORE_TEMPORARY_CREDENTIAL | `CLIENT_STORE_TEMPORARY_CREDENTIAL` | 🟢 Optional | Default `true` on every platform. A value other than `true` or `false` is ignored with a warning. | [client-store-temporary-credential-default-on-every-platform](../behavior_differences/auth/client-store-temporary-credential-default-on-every-platform.yaml), [mfa-token-cache-follows-client-store-temporary-credential](../behavior_differences/auth/mfa-token-cache-follows-client-store-temporary-credential.yaml) |
| DISABLE_SAML_URL_CHECK | `DISABLE_SAML_URL_CHECK` | 🟢 Optional | Default `false`. | |
| DISABLE_CONSOLE_LOGIN | `DISABLE_CONSOLE_LOGIN` | 🟢 Optional | Ignored; `false` logs a warning. | [console-login-flow-not-supported](../behavior_differences/connection/console-login-flow-not-supported.yaml) |
| OAUTHCLIENTID, OAUTHCLIENTSECRET, OAUTHSCOPE, OAUTHAUTHORIZATIONURL, OAUTHTOKENREQUESTURL, OAUTHREDIRECTURI | the property, or `oauth_client_id`, `oauth_client_secret`, `oauth_scope`, `oauth_authorization_url`, `oauth_token_request_url`, `oauth_redirect_uri` | ⚠️ Depends on `AUTHENTICATOR` | | [oauth-settings-not-prevalidated](../behavior_differences/connection/oauth-settings-not-prevalidated.yaml), [oauth-endpoints-require-https](../behavior_differences/connection/oauth-endpoints-require-https.yaml) |
| OAUTHENABLESINGLEUSEREFRESHTOKENS | `OAUTHENABLESINGLEUSEREFRESHTOKENS`, `oauth_enable_single_use_refresh_tokens` | 🟢 Optional | Default `false`. | |
| WORKLOAD_IDENTITY_PROVIDER | `WORKLOAD_IDENTITY_PROVIDER` | ⚠️ Depends on `AUTHENTICATOR` | | |
| WORKLOAD_IDENTITY_ENTRA_RESOURCE | `WORKLOAD_IDENTITY_ENTRA_RESOURCE` | 🟢 Optional | | |
| WORKLOAD_IMPERSONATION_PATH | `WORKLOAD_IMPERSONATION_PATH`, `workload_identity_impersonation_path` | 🟢 Optional | | [azure-wif-impersonation-path-applied](../behavior_differences/connection/azure-wif-impersonation-path-applied.yaml) |
| WORKLOAD_IDENTITY_HOST | `WORKLOAD_IDENTITY_HOST`, `wif_host` | 🟢 Optional | AWS only: a host, optionally with a port, or an http(s) URL without a path, query or user info. | |
| WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN | `WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN` | 🟢 Optional | AWS only: `true` gets the token from AWS STS `GetWebIdentityToken`. | |
| TOKEN_FILE_PATH | `TOKEN_FILE_PATH` | 🟢 Optional | File the token is read from, in place of `TOKEN`. | [pat-token-file-path](../behavior_differences/connection/pat-token-file-path.yaml) |
| USEPROXY | `USEPROXY` | 🟢 Optional | Default `false`. When `false` the other proxy keys, under any of their names, are ignored and the connection does not use a proxy. When `true`, `PROXYHOST` and `PROXYPORT` are required unless `USE_PROXY_ENV` is `true`. | |
| PROXYHOST | `PROXYHOST`, `proxy_host` | ⚠️ Depends on `USEPROXY` | Host of the proxy. Required when `USEPROXY` is `true`. | |
| PROXYPORT | `PROXYPORT`, `proxy_port` | ⚠️ Depends on `USEPROXY` | Port of the proxy, 1 to 65535; otherwise Open fails with 270008. Required when `USEPROXY` is `true`. | |
| PROXYUSER | `PROXYUSER`, `proxy_user` | 🟢 Optional | User for the proxy, sent with Basic authentication only. Requires `PROXYPASSWORD`. | [proxy-auth-basic-only](../behavior_differences/connection/proxy-auth-basic-only.yaml) |
| PROXYPASSWORD | `PROXYPASSWORD`, `proxy_password` | ⚠️ Depends on `PROXYUSER` | Password for the proxy. | [proxy-auth-basic-only](../behavior_differences/connection/proxy-auth-basic-only.yaml) |
| NONPROXYHOSTS | `NONPROXYHOSTS` | 🟢 Optional | Hosts that bypass the proxy, separated by `\|`; read when `USEPROXY` is `true`. Supports hosts, `*.domain` suffixes and a lone `*`; other entries are ignored with a warning. | [nonproxyhosts-host-and-suffix-only](../behavior_differences/connection/nonproxyhosts-host-and-suffix-only.yaml) |
| NO_PROXY | `NO_PROXY` | 🟢 Optional | Hosts that bypass the proxy, as a comma-separated list in the core's format; used instead of `NONPROXYHOSTS` when set. Read when `USEPROXY` is `true`. | |
| USE_PROXY_ENV | `USE_PROXY_ENV` | 🟢 Optional | `true` reads the proxy from the `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` environment variables; read when `USEPROXY` is `true`. A proxy set with `PROXYHOST` takes precedence. Default: the environment is not read. | |
| LOGIN_TIMEOUT | `LOGIN_TIMEOUT` | 🟢 Optional | Seconds the login may take, with `ms`, `s` or `m` units; 0 or a negative number is no limit. The smallest of this, `CONNECTION_TIMEOUT` and `RETRY_TIMEOUT` among those you set is used. Default 300. `DbConnection.ConnectionTimeout` is 300 before `Open` and this value after it. | |
| CONNECTION_TIMEOUT | `CONNECTION_TIMEOUT` | 🟢 Optional | Same as `LOGIN_TIMEOUT`; kept for compatibility. | |
| RETRY_TIMEOUT | `RETRY_TIMEOUT` | 🟢 Optional | Deprecated: use `LOGIN_TIMEOUT`. A value below 300 seconds is raised to 300. | |
| MAXHTTPRETRIES | `MAXHTTPRETRIES` | 🟢 Optional | Retries after the first attempt; sent as `RETRY_MAX_ATTEMPTS` one higher. Default 7; 1 to 6 is raised to 7; 0 or a negative number is no limit. Setting `RETRY_MAX_ATTEMPTS` yourself takes precedence. | [max-http-retries-exhausted-error](../behavior_differences/connection/max-http-retries-exhausted-error.yaml) |
| DISABLERETRY | `DISABLERETRY` | 🟢 Optional | `true` allows one attempt per request. | [disable-retry-stops-network-error-retries](../behavior_differences/connection/disable-retry-stops-network-error-retries.yaml) |
| FORCERETRYON404 | `FORCERETRYON404` | 🟢 Optional | `true` also retries HTTP status 404, by adding it to `RETRY_EXTRA_STATUS_CODES`. | |
| BROWSER_RESPONSE_TIMEOUT | `BROWSER_RESPONSE_TIMEOUT` | 🟢 Optional | Seconds the `externalbrowser` and `oauth_authorization_code` authenticators wait for the browser; default 120. A timeout fails with 270057. The Okta and `oauth_client_credentials` authenticators are bound by the login timeout. | |
| CLEANUP_WAIT | `CLEANUP_WAIT` | 🟢 Optional | How long cancelling a query waits for the request that aborts it, with `ms`, `s` or `m` units. 0 returns at once; the default of -1 waits until the request ends. | |
| ABORT_REQUEST_TIMEOUT | `ABORT_REQUEST_TIMEOUT` | 🟢 Optional | How long the request that aborts a cancelled query may take. Default 120 seconds, also for a negative number; 0 is no limit. | |
| RETRY_MAX_ATTEMPTS | `RETRY_MAX_ATTEMPTS` | 🟢 Optional | Attempts per HTTP request, the first included. Default 8. | |
| RETRY_EXTRA_STATUS_CODES | `RETRY_EXTRA_STATUS_CODES` | 🟢 Optional | Comma-separated HTTP status codes retried besides the ones always retried. | |
| RETRY_BACKOFF_BASE_MS, RETRY_BACKOFF_FACTOR, RETRY_BACKOFF_CAP_MS, RETRY_BACKOFF_JITTER | same as the property | 🟢 Optional | First wait between attempts in milliseconds, its growth factor, the longest wait in milliseconds, and whether waits are randomized. | |
| MINTLS, MAXTLS | `MINTLS`, `MAXTLS`; also `MIN_TLS_VERSION`, `MAX_TLS_VERSION` | 🟢 Optional | Lowest and highest TLS version the connection accepts: `tls12` or `tls13`. Default `tls12` and `tls13`. | [tls-min-above-max-message](../behavior_differences/connection/tls-min-above-max-message.yaml) |
| CERTREVOCATIONCHECKMODE | `CERTREVOCATIONCHECKMODE`; also `CRL_CHECK_MODE` | 🟢 Optional | `ENABLED`, `ADVISORY` or `DISABLED`, in any casing; default `DISABLED`. `NATIVE` is read as `ENABLED` with a warning. | [cert-revocation-native-mode-uses-driver-crl](../behavior_differences/connection/cert-revocation-native-mode-uses-driver-crl.yaml) |
| ENABLECRLDISKCACHING, ENABLECRLINMEMORYCACHING | same as the property | 🟢 Optional | Whether certificate revocation lists are cached on disk and in memory. Default `true`. | |
| ALLOWCERTIFICATESWITHOUTCRLURL | `ALLOWCERTIFICATESWITHOUTCRLURL` | 🟢 Optional | Whether a certificate that names no revocation list passes the check. Default `false`. | |
| CRLDOWNLOADTIMEOUT | `CRLDOWNLOADTIMEOUT` | 🟢 Optional | Seconds a download of a revocation list may take; greater than 0, default 10. | |
| CRLDOWNLOADMAXSIZE | `CRLDOWNLOADMAXSIZE` | 🟢 Optional | Most bytes a revocation list may have; greater than 0, default 20971520 (20 MiB). | |
| SERVICE_POINT_CONNECTION_LIMIT | `SERVICE_POINT_CONNECTION_LIMIT` | 🟢 Optional | Ignored with a warning. | [service-point-connection-limit-ignored](../behavior_differences/connection/service-point-connection-limit-ignored.yaml) |
| CUSTOM_ROOT_STORE_PATH | `CUSTOM_ROOT_STORE_PATH` | 🟢 Optional | PEM file of the root certificates trusted instead of the system's. | [custom-root-store-path](../behavior_differences/connection/custom-root-store-path.yaml) |
| UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK | `UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK` | 🟢 Optional | `true` reads `connections.toml` even when other users can access it. | |
| CLIENT_SESSION_KEEP_ALIVE | `CLIENT_SESSION_KEEP_ALIVE` | 🟢 Optional | Sent to Snowflake as a session parameter. | |
| TIMEZONE, CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY, CLIENT_PREFETCH_THREADS, DOTNET_QUERY_RESULT_FORMAT | same as the property | 🟢 Optional | Sent to Snowflake as session parameters. | [session-parameters-in-connection-string](../behavior_differences/connection/session-parameters-in-connection-string.yaml) |
| LOG_QUERY_TEXT, LOG_QUERY_PARAMETERS, LOG_MAX_QUERY_LENGTH | same as the property | 🟢 Optional | Whether query text and parameters are logged, and the longest query text logged. | |
| ALLOW_NUMBER_OVERFLOW_AS_STRING | `ALLOW_NUMBER_OVERFLOW_AS_STRING` | 🟢 Optional | Boolean, default `false`. Read by the driver and not sent to Snowflake; see [Numbers outside the `decimal` range](Conversions.md#numbers-outside-the-decimal-range). | [number-overflow-as-string-only-outside-decimal](../behavior_differences/types/number-overflow-as-string-only-outside-decimal.yaml) |

## Environment variables

| Variable | Meaning |
|---|---|
| `SNOWFLAKE_HOME` | Folder holding `connections.toml`. Default: `~/.snowflake`. |
| `SNOWFLAKE_DEFAULT_CONNECTION_NAME` | Profile of `connections.toml` used when the connection string is empty. Default: `default`. |
