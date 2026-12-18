# Removed and changed API between 4.x and 5.x

All names below are in the 4.x public API (`net.snowflake.client.api.*`). The tables list what does
not compile on 5.0.0 and what to use instead. Everything else in `net.snowflake.client.api` is
source compatible.

## Removed

| 4.x API | On 5.x |
| --- | --- |
| `net.snowflake.client.api.http.HttpHeadersCustomizer` and `SnowflakeDataSource.setHttpHeadersCustomizers(List)` | Removed, no substitute. Delete the customizer and the call, and report what the customizer added. See `http-headers-customizer-not-ported`. |
| `SnowflakeConnection.getSessionParameter(String)` | Removed. Read the value with SQL, for example `SHOW PARAMETERS LIKE 'TIMEZONE' IN SESSION` and read the `value` column, or `SELECT CURRENT_...` functions for session context. |
| `new SnowflakeSQLException(SFException)` | Constructor removed. Use `new SnowflakeSQLException(ErrorCode, Object...)` (public `net.snowflake.client.api.exception.ErrorCode`) or `new SnowflakeSQLException(String message)`. `SFException` is an internal class and does not exist on 5.x. |
| `ErrorCode.errorMessageResource` (public static field) | Removed. Do not read the message bundle name. |
| `SnowflakeDataSource.setNetworkTimeout(int)` | Removed. Set the timeout in the connection URL or properties, see `timeout-properties-whole-seconds`. |
| `SnowflakeDataSource.setEnablePutGet(boolean)` | Removed. `enablePutGet` is still a connection property: put `enablePutGet=true` in the URL passed to `setUrl`. |
| `SnowflakeDataSource.setStringsQuotedForColumnDef(boolean)` | Removed. `STRINGS_QUOTED_FOR_COLUMN_DEF` is still a connection property: put it in the URL passed to `setUrl`. |
| `SnowflakeDataSource.setOcspFailOpen(boolean)` | Removed. OCSP is not supported on 5.x, see `ocsp-not-supported`; delete the call and report it. |
| `SnowflakeDataSource.setClientConfigFile(String)` | Removed. Easy Logging is not supported, see `easy-logging-not-supported`. |
| `SnowflakeDataSource.setDisableGcsDefaultCredentials(boolean)` | Removed, with no documented replacement. Delete the call and report it. |
| `SnowflakeDataSource.setEnableClientRequestMfaToken(boolean)` | Removed. `clientStoreTemporaryCredential` now covers MFA token caching, see `mfa-token-cache-param-consolidated`. Use `setClientStoreTemporaryCredential`. |
| `SnowflakeConnectionPoolDataSource` setters of the same names | Same removals as `SnowflakeDataSource`. |

## Renamed

| 4.x API | 5.x API |
| --- | --- |
| `SnowflakeDataSource.setEnableClientStoreTemporaryCredential(boolean)` | `SnowflakeDataSource.setClientStoreTemporaryCredential(boolean)` |

## Signature changes

| 4.x API | On 5.x |
| --- | --- |
| `net.snowflake.client.api.driver.SnowflakeDriver.acceptsURL(String)` | Declares `throws SQLException`, as `java.sql.Driver` does. Code that calls it through the `SnowflakeDriver` type must catch or declare the exception. |

## Internal packages

Classes under `net.snowflake.client.internal` are implementation details. Their names and layout
differ between 4.x and 5.x. Replace any use with the public API (for example `SnowflakeDataSource`
for `SnowflakeBasicDataSource`, `ErrorCode` plus `SnowflakeSQLException` for `SFException`), or
with plain `java.sql` calls.

## Added in 5.x

`SnowflakeDataSource` gained `setDatabase`, `setPat`, `setOktaUsername` and the OAuth setters
(`setOauthToken`, `setOauthClientId`, `setOauthClientSecret`, `setOauthAuthorizationUrl`,
`setOauthTokenRequestUrl`, `setOauthRedirectUri`, `setOauthScope`,
`setOauthEnableSingleUseRefreshTokens`). `net.snowflake.client.api.driver` gained `ConnectionFactory`,
`DriverVersion` and `FipsStatus`. None of these is needed to keep an existing application working.
