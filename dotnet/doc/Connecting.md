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
`EXPIRATIONTIMEOUT`, `POOLINGENABLED`, `CONNECTION_TIMEOUT`, `RETRY_TIMEOUT`,
`DISABLE_CONSOLE_LOGIN`) or keys it does not support yet (`USEPROXY`, `PROXYHOST`, `PROXYPORT`,
`PROXYUSER`, `PROXYPASSWORD`, `NONPROXYHOSTS`); those settings still apply. A connection string that
sets any other key ignores the file, and keys missing from it are not filled from the profile.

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
  `EXPIRATIONTIMEOUT`, `POOLINGENABLED`, `CONNECTION_TIMEOUT` and `RETRY_TIMEOUT`.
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
| 270008 `INVALID_CONNECTION_STRING` | The connection string is malformed, or a value is invalid. |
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
| ALLOWUNDERSCORESINHOST | `ALLOWUNDERSCORESINHOST` | 🟢 Optional | Default `false`. A value other than `true` or `false` is ignored with a warning. | |
| SCHEME | `SCHEME`, `protocol` | 🟢 Optional | Default `https`. Any other value logs a warning. | |
| PORT | `PORT` | 🟢 Optional | Default `443`. | |
| USER | `USER` | ⚠️ Depends on `AUTHENTICATOR` | | [external-browser-requires-user](../behavior_differences/connection/external-browser-requires-user.yaml) |
| PASSWORD | `PASSWORD` | ⚠️ Depends on `AUTHENTICATOR` | | |
| DB | `DB`, `database` | 🟢 Optional | | |
| SCHEMA, WAREHOUSE, ROLE | `SCHEMA`, `WAREHOUSE`, `ROLE` | 🟢 Optional | | |
| SECONDARY_ROLES | `SECONDARY_ROLES` | 🟢 Optional | Sent upper-cased. | |
| APPLICATION | `APPLICATION` | 🟢 Optional | Default: the name of the running process. A letter followed by 1 to 50 letters, digits, `.`, `-` or `_`; otherwise Open fails with 270055. | [empty-application-sends-process-name](../behavior_differences/connection/empty-application-sends-process-name.yaml) |
| VALIDATE_DEFAULT_PARAMETERS | `VALIDATE_DEFAULT_PARAMETERS` | 🟢 Optional | Default `true`. A value other than `true` or `false` is ignored with a warning. | |
| QUERY_TAG | `QUERY_TAG` | 🟢 Optional | | |
| AUTHENTICATOR | `AUTHENTICATOR` | 🟢 Optional | Unset selects `snowflake_jwt` when `PRIVATE_KEY_FILE` or `PRIVATE_KEY` is set, `snowflake` otherwise. An unknown value fails Open with 270011. | [authenticator-accepts-more-values](../behavior_differences/connection/authenticator-accepts-more-values.yaml), [key-pair-authenticator-inferred](../behavior_differences/auth/key-pair-authenticator-inferred.yaml) |
| PRIVATE_KEY_FILE | `PRIVATE_KEY_FILE` | 🟢 Optional | When `PRIVATE_KEY` is also set, the key is read from the file and `PRIVATE_KEY` is ignored with a warning. | [private-key-file-permissions-checked](../behavior_differences/connection/private-key-file-permissions-checked.yaml) |
| PRIVATE_KEY | `PRIVATE_KEY` | 🟢 Optional | | [private-key-accepts-base64](../behavior_differences/connection/private-key-accepts-base64.yaml) |
| PRIVATE_KEY_PWD | `PRIVATE_KEY_PWD` | 🟢 Optional | | |
| TOKEN | `TOKEN` | ⚠️ Depends on `AUTHENTICATOR` | | |
| PASSCODE | `PASSCODE` | 🟢 Optional | | |
| PASSCODEINPASSWORD | `PASSCODEINPASSWORD` | 🟢 Optional | Default `false`. | [passcode-in-password-split-before-sending](../behavior_differences/connection/passcode-in-password-split-before-sending.yaml) |
| CLIENT_STORE_TEMPORARY_CREDENTIAL | `CLIENT_STORE_TEMPORARY_CREDENTIAL` | 🟢 Optional | Default `true` on Windows, `false` elsewhere. A value other than `true` or `false` is ignored with a warning. | |
| DISABLE_SAML_URL_CHECK | `DISABLE_SAML_URL_CHECK` | 🟢 Optional | Default `false`. | |
| DISABLE_CONSOLE_LOGIN | `DISABLE_CONSOLE_LOGIN` | 🟢 Optional | Ignored; `false` logs a warning. | [console-login-flow-not-supported](../behavior_differences/connection/console-login-flow-not-supported.yaml) |
| OAUTHCLIENTID, OAUTHCLIENTSECRET, OAUTHSCOPE, OAUTHAUTHORIZATIONURL, OAUTHTOKENREQUESTURL, OAUTHREDIRECTURI | same as the property | ⚠️ Depends on `AUTHENTICATOR` | | [oauth-settings-not-prevalidated](../behavior_differences/connection/oauth-settings-not-prevalidated.yaml), [oauth-endpoints-require-https](../behavior_differences/connection/oauth-endpoints-require-https.yaml) |
| OAUTHENABLESINGLEUSEREFRESHTOKENS | `OAUTHENABLESINGLEUSEREFRESHTOKENS` | 🟢 Optional | Default `false`. A value other than `true` or `false` is ignored with a warning. | |
| WORKLOAD_IDENTITY_PROVIDER | `WORKLOAD_IDENTITY_PROVIDER` | ⚠️ Depends on `AUTHENTICATOR` | | |
| WORKLOAD_IDENTITY_ENTRA_RESOURCE | `WORKLOAD_IDENTITY_ENTRA_RESOURCE` | 🟢 Optional | | |
| WORKLOAD_IMPERSONATION_PATH | `WORKLOAD_IMPERSONATION_PATH` | 🟢 Optional | | [azure-wif-impersonation-path-applied](../behavior_differences/connection/azure-wif-impersonation-path-applied.yaml) |
| WORKLOAD_IDENTITY_HOST | `WORKLOAD_IDENTITY_HOST` | 🟢 Optional | AWS only: a host, optionally with a port, or an http(s) URL without a path, query or user info. | |
| USEPROXY | `USEPROXY` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |
| PROXYHOST | `PROXYHOST` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |
| PROXYPORT | `PROXYPORT` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |
| PROXYUSER | `PROXYUSER` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |
| PROXYPASSWORD | `PROXYPASSWORD` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |
| NONPROXYHOSTS | `NONPROXYHOSTS` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | |

## Environment variables

| Variable | Meaning |
|---|---|
| `SNOWFLAKE_HOME` | Folder holding `connections.toml`. Default: `~/.snowflake`. |
| `SNOWFLAKE_DEFAULT_CONNECTION_NAME` | Profile of `connections.toml` used when the connection string is empty. Default: `default`. |
| LOGIN_TIMEOUT | `LOGIN_TIMEOUT` | 🟢 Optional | Seconds the login may take, with `ms`, `s` or `m` units; 0 or a negative number is no limit. The smallest of this, `CONNECTION_TIMEOUT` and `RETRY_TIMEOUT` among those you set is used. Default 300. `DbConnection.ConnectionTimeout` is 300 before `Open` and this value after it. | |
| CONNECTION_TIMEOUT | `CONNECTION_TIMEOUT` | 🟢 Optional | Same as `LOGIN_TIMEOUT`; kept for compatibility. | |
| RETRY_TIMEOUT | `RETRY_TIMEOUT` | 🟢 Optional | Deprecated: use `LOGIN_TIMEOUT`. A value below 300 seconds is raised to 300. | |
| MAXHTTPRETRIES | `MAXHTTPRETRIES` | 🟢 Optional | Retries after the first attempt; sent as `RETRY_MAX_ATTEMPTS` one higher. Default 7; 1 to 6 is raised to 7; 0 or a negative number is no limit. Setting `RETRY_MAX_ATTEMPTS` yourself takes precedence. | [max-http-retries-exhausted-error](../behavior_differences/connection/max-http-retries-exhausted-error.yaml) |
| DISABLERETRY | `DISABLERETRY` | 🟢 Optional | `true` allows one attempt per request. | [disable-retry-stops-network-error-retries](../behavior_differences/connection/disable-retry-stops-network-error-retries.yaml) |
| FORCERETRYON404 | `FORCERETRYON404` | 🟢 Optional | `true` also retries HTTP status 404, by adding it to `RETRY_EXTRA_STATUS_CODES`. | |
| BROWSER_RESPONSE_TIMEOUT | `BROWSER_RESPONSE_TIMEOUT` | 🟢 Optional | Seconds the `externalbrowser` and `oauth_authorization_code` authenticators wait for the browser; default 120. A timeout fails with 270057. The Okta and `oauth_client_credentials` authenticators are bound by the login timeout. | |
| CLEANUP_WAIT | `CLEANUP_WAIT` | 🟢 Optional | How long cancelling a query waits for the request that aborts it, with `ms`, `s` or `m` units. 0 returns at once; the default of -1 waits until the request ends. | |
| ABORT_REQUEST_TIMEOUT | `ABORT_REQUEST_TIMEOUT` | 🟢 Optional | How long the request that aborts a cancelled query may take. Default 120 seconds, also for a negative number; 0 is no limit. | |
