# Credential managers

The driver can cache tokens from MFA and SSO logins so a later connection for
the same user and account does not prompt again. The credential manager decides
where those tokens are stored. It is selected process-wide through
`SnowflakeCredentialManagerFactory` in `Snowflake.Data.Client`, which keeps the
API of the previous driver version
([snowflake-connector-net](https://github.com/snowflakedb/snowflake-connector-net)).

Caching is controlled per connection by `CLIENT_STORE_TEMPORARY_CREDENTIAL`
(see [Connecting](Connecting.md)). When it is `false`, the connection neither
reads nor writes cached tokens, and no credential manager is called for it.

## Selecting a manager

| Method | Store |
|---|---|
| `UseDefaultCredentialManager()` | macOS Keychain, Windows Credential Manager, or on Linux the file `credential_cache_v2.json`. This is the initial selection. |
| `UseFileCredentialManager()` | The file `credential_cache_v2.json` on macOS and Linux. Throws `PlatformNotSupportedException` on Windows. |
| `UseWindowsCredentialManager()` | Windows Credential Manager, the same store as the default. Throws `PlatformNotSupportedException` on other operating systems. |
| `UseInMemoryCredentialManager()` | Process memory. Tokens are lost when the process exits. |
| `SetCredentialManager(manager)` | Your `ISnowflakeCredentialManager` implementation. A null argument throws `SnowflakeDbException`. Passing the manager that is already selected does nothing. |
| `GetCredentialManager()` | Returns the selected manager. |

The selection applies to every connection in the process. If the driver cannot
install the new store, the method throws `SnowflakeDbException` and the previous
manager stays selected.

The managers returned for the default and file stores do not accept direct
calls: `GetCredentials`, `SaveCredentials`, and `RemoveCredentials` on them throw
`NotSupportedException`. The in-memory manager and custom managers accept direct
calls.

## Writing a custom manager

```csharp
public sealed class VaultCredentialManager : ISnowflakeCredentialManager
{
    public string GetCredentials(string key) => _vault.TryRead(key) ?? string.Empty;
    public void SaveCredentials(string key, string token) => _vault.Write(key, token);
    public void RemoveCredentials(string key) => _vault.Delete(key);
}

SnowflakeCredentialManagerFactory.SetCredentialManager(new VaultCredentialManager());
```

### Keys and values

- Keys have the form `SnowflakeTokenCache.v2.<TokenType>.<sha256hex>`. Store
  and look up each key exactly as given; it does not need to be parsed.
- Return `string.Empty` or `null` from `GetCredentials` when nothing is stored.
  The login then goes through the interactive MFA or SSO flow.
- A token whose UTF-8 encoding is larger than 1 MiB is treated as a read
  failure.
- Your manager is responsible for protecting the tokens it stores.

### Threads and timeouts

- The driver calls the manager on one of its own native threads, not on the
  thread that called `Open` or `OpenAsync`. `AsyncLocal` values, the
  `ExecutionContext`, thread-static state, and the synchronization context of
  the caller are not visible inside the manager.
- Several connections can call the manager at the same time, so it must be
  thread-safe.
- There is no timeout. A call that never returns blocks that connection's login.
  MFA and SSO logins for one user and host wait for each other before reading
  the cache, so a hung call also blocks those other logins. Logins for other
  users and hosts are unaffected.

### Failures

An exception thrown by the manager does not fail the login. The driver logs a
warning with the operation name and the exception type, without the key, the
token, or the exception message, and continues without the cached token. A
failed `SaveCredentials` means the next connection prompts again.

### Lifetime

The driver keeps a reference to your manager after you select a different one.
A login that started before the switch finishes with the manager it started
with, including saving the token it receives. The driver releases the reference
once every such login has finished.

On .NET Framework, a custom or in-memory manager selected from a secondary
AppDomain is unsupported: the driver keeps calling into that domain after it
unloads. .NET (Core) has a single AppDomain, so this does not apply there.

## Compared with the previous driver version

| Behavior | Previous driver version | This driver |
|---|---|---|
| Default store on macOS and Linux | File `credential_cache_v1.json` | Keychain on macOS, file `credential_cache_v2.json` on Linux |
| Tokens cached by the previous driver version | — | Not read; the first connection after upgrade signs in again |
| Thread that runs a custom manager | The thread that is logging in | A driver thread |
| Exception thrown by a custom manager | Fails the login | Logged; the login continues |
| Direct calls on the default and file managers | Supported | `NotSupportedException` |
| Exception for an unsupported platform | `Exception` | `PlatformNotSupportedException`, same message |

These differences are recorded as behavior differences:

- [`credential-cache-native-keystore-default`](../behavior_differences/auth/credential-cache-native-keystore-default.yaml)
- [`credential-cache-file-format-and-locking`](../behavior_differences/auth/credential-cache-file-format-and-locking.yaml)
- [`credential-cache-windows-entry-format`](../behavior_differences/auth/credential-cache-windows-entry-format.yaml)
- [`credential-manager-callbacks-run-on-native-threads`](../behavior_differences/auth/credential-manager-callbacks-run-on-native-threads.yaml)
- [`credential-cache-errors-best-effort`](../behavior_differences/auth/credential-cache-errors-best-effort.yaml)
- [`credential-manager-builtin-direct-calls-unsupported`](../behavior_differences/auth/credential-manager-builtin-direct-calls-unsupported.yaml)
- [`credential-manager-platform-guard-exception-type`](../behavior_differences/auth/credential-manager-platform-guard-exception-type.yaml)
- [`credential-manager-secondary-appdomain-unsupported`](../behavior_differences/auth/credential-manager-secondary-appdomain-unsupported.yaml)
