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
- Defaults for parameters you do not set are applied when the connection opens; the builder does not
  show them.
- `DB`, `SCHEMA`, `WAREHOUSE` and `ROLE` keep the double quotes written around them, so
  `DB="MyDb"` selects the case-sensitive database `MyDb`. Inside quotes, `""` stands for one `"`.
- A key the driver does not recognize is logged as a warning and sent to Snowflake at login as a
  session parameter, with the key upper-cased. Check the spelling of driver options: a misspelled
  option is sent to the server.
- When the connection string is empty, the driver uses the default profile of `connections.toml`
  (see [connections.toml](#connectionstoml)).

## connections.toml

When the connection string is empty, the connection reads its parameters from a profile of
`connections.toml`. The file is in the folder named by `SNOWFLAKE_HOME`, and the profile is the
one named by `SNOWFLAKE_DEFAULT_CONNECTION_NAME` (see [Environment variables](#environment-variables)).
A connection string that sets any key ignores the file, and keys missing from it are not filled
from the profile.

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
- The settings the .NET driver reads itself cannot be set from a profile and keep their
  defaults: `MAXPOOLSIZE`, `MINPOOLSIZE`, `CHANGEDSESSION`, `WAITINGFORIDLESESSIONTIMEOUT`,
  `EXPIRATIONTIMEOUT`, `POOLINGENABLED`, `CONNECTION_TIMEOUT` and `RETRY_TIMEOUT`.
- Values are used as written. The defaults, quoting and checks described in
  [How parameters are read](#how-parameters-are-read) do not apply.
- After `Open`, `ConnectionString` is still empty.

The previous .NET driver read a profile as a connection string; see
[`toml-profile-keys-use-core-names`](../behavior_differences/connection/toml-profile-keys-use-core-names.yaml)
and [`toml-connection-not-found-error-code`](../behavior_differences/connection/toml-connection-not-found-error-code.yaml).

## Errors

| Error code | Meaning |
|---|---|
| 270006 `MISSING_CONNECTION_PROPERTY` | A required parameter is missing. |
| 270008 `INVALID_CONNECTION_STRING` | The connection string is malformed, or a value is invalid. |

## Connection Properties Reference

Each row lists every accepted name. A parameter that behaves differently from the previous .NET
driver links its behavior difference.

| Connection Property | Accepted names | Required | Comment | Behavior difference |
|---|---|---|---|---|
| USEPROXY | `USEPROXY` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |
| PROXYHOST | `PROXYHOST` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |
| PROXYPORT | `PROXYPORT` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |
| PROXYUSER | `PROXYUSER` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |
| PROXYPASSWORD | `PROXYPASSWORD` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |
| NONPROXYHOSTS | `NONPROXYHOSTS` | 🟢 Optional | Not supported yet; ignored with a warning, and the connection does not use a proxy. | [`proxy-keys-ignored`](../behavior_differences/connection/proxy-keys-ignored.yaml) |

## Environment variables

| Variable | Meaning |
|---|---|
| `SNOWFLAKE_HOME` | Folder holding `connections.toml`. Default: `~/.snowflake`. |
| `SNOWFLAKE_DEFAULT_CONNECTION_NAME` | Profile of `connections.toml` used when the connection string is empty. Default: `default`. |
