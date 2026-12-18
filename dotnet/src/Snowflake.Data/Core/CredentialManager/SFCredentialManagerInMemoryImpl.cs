using System.Net;
using System.Security;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.CredentialManager;

/// <summary>
/// Process-local credential store. Values are held in <see cref="SecureString"/> and guarded by a reader-writer lock.
/// </summary>
/// <remarks>
/// Log entries name the operation and do not include the key or the credential.
/// </remarks>
internal sealed class SFCredentialManagerInMemoryImpl : ISnowflakeCredentialManager
{
    /// <summary>The process-wide store installed by <c>UseInMemoryCredentialManager</c>.</summary>
    internal static readonly SFCredentialManagerInMemoryImpl Instance = new();

    private readonly ILogger _logger;
    private readonly ReaderWriterLockSlim _lock = new();
    private readonly Dictionary<string, SecureString> _credentials = new();

    /// <summary>Creates an empty store that logs through the driver logger.</summary>
    internal SFCredentialManagerInMemoryImpl()
        : this(LoggerProvider.GetLogger<SFCredentialManagerInMemoryImpl>())
    {
    }

    /// <summary>Creates an empty store that logs through <paramref name="logger"/>.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="logger"/> is null.</exception>
    internal SFCredentialManagerInMemoryImpl(ILogger logger)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(logger, nameof(logger));
        _logger = logger;
    }

    public string GetCredentials(string key)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(key, nameof(key));

        _logger.LogDebug("Reading an in-memory credential");
        var found = false;
        var value = string.Empty;
        _lock.EnterReadLock();
        try
        {
            if (_credentials.TryGetValue(key, out var secure))
            {
                value = Decode(secure);
                found = true;
            }
        }
        finally
        {
            _lock.ExitReadLock();
        }

        if (!found)
            _logger.LogDebug("No in-memory credential is stored for the key");
        return value;
    }

    public void RemoveCredentials(string key)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(key, nameof(key));

        _logger.LogDebug("Removing an in-memory credential");
        _lock.EnterWriteLock();
        try
        {
            if (_credentials.TryGetValue(key, out var secure))
            {
                _credentials.Remove(key);
                secure.Dispose();
            }
        }
        finally
        {
            _lock.ExitWriteLock();
        }
    }

    public void SaveCredentials(string key, string token)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(key, nameof(key));

        _logger.LogDebug("Saving an in-memory credential");
        var secure = Encode(token);
        var locked = false;
        var stored = false;
        try
        {
            _lock.EnterWriteLock();
            locked = true;
            _credentials.TryGetValue(key, out var previous);
            _credentials[key] = secure;
            stored = true;
            previous?.Dispose();
        }
        finally
        {
            if (locked)
                _lock.ExitWriteLock();
            if (!stored)
                secure.Dispose();
        }
    }

    private static SecureString Encode(string token) =>
        new NetworkCredential(string.Empty, token ?? string.Empty).SecurePassword;

    private static string Decode(SecureString secure) =>
        new NetworkCredential(string.Empty, secure).Password;
}
