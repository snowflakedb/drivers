using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interop;

namespace Snowflake.Data.Core.CredentialManager;

/// <summary>
/// Process credential-manager selection. Writes take <see cref="LockObject"/> and then call sf_core;
/// <see cref="GetCredentialManager"/> reads the current manager with <see cref="Volatile.Read{T}(ref T)"/>.
/// </summary>
internal sealed class CredentialManagerRegistry
{
    private const string FileOnWindowsMessage = "File credential manager implementation is not supported on Windows";

    private const string WindowsOffWindowsMessage = "Windows native credential manager implementation can be used only on Windows";

    private readonly SfCoreTokenCacheBridge _bridge;
    private readonly Func<bool> _isWindows;
    private readonly ILogger _logger;
    private readonly LockObject _lock = new();
    private ISnowflakeCredentialManager _current;

    /// <summary>Starts on <see cref="SfCoreManagedCredentialManager.DefaultInstance"/> without calling native code.</summary>
    /// <exception cref="ArgumentNullException">A collaborator is null.</exception>
    internal CredentialManagerRegistry(SfCoreTokenCacheBridge bridge, Func<bool> isWindows, ILogger logger)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(bridge, nameof(bridge));
        ArgumentNullExceptionHelper.ThrowIfNull(isWindows, nameof(isWindows));
        ArgumentNullExceptionHelper.ThrowIfNull(logger, nameof(logger));
        _bridge = bridge;
        _isWindows = isWindows;
        _logger = logger;
        _current = SfCoreManagedCredentialManager.DefaultInstance;
    }

    /// <summary>Selects the platform keystore.</summary>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when native configuration fails. The current manager stays in place.</exception>
    internal void UseDefaultCredentialManager() =>
        SetCredentialManager(SfCoreManagedCredentialManager.DefaultInstance);

    /// <summary>Selects <see cref="SFCredentialManagerInMemoryImpl.Instance"/>.</summary>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when native configuration fails. The current manager stays in place.</exception>
    internal void UseInMemoryCredentialManager() =>
        SetCredentialManager(SFCredentialManagerInMemoryImpl.Instance);

    /// <summary>Selects the file store. Windows is rejected before native code runs.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is running on Windows.</exception>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when native configuration fails. The current manager stays in place.</exception>
    internal void UseFileCredentialManager()
    {
        EnsureFileStoreIsSupported();
        SetCredentialManager(SfCoreManagedCredentialManager.FileInstance);
    }

    /// <summary>On Windows, selects the same manager as <see cref="UseDefaultCredentialManager"/>. Other operating systems are rejected.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is not running on Windows.</exception>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when native configuration fails. The current manager stays in place.</exception>
    internal void UseWindowsCredentialManager()
    {
        EnsureWindowsStoreIsSupported();
        SetCredentialManager(SfCoreManagedCredentialManager.DefaultInstance);
    }

    /// <summary>Rejects the file store on Windows before native code runs.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is running on Windows.</exception>
    internal void EnsureFileStoreIsSupported()
    {
        if (!_isWindows())
            return;

        _logger.LogError(FileOnWindowsMessage);
        throw new PlatformNotSupportedException(FileOnWindowsMessage);
    }

    /// <summary>Rejects the Windows store on other operating systems before native code runs.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is not running on Windows.</exception>
    internal void EnsureWindowsStoreIsSupported()
    {
        if (_isWindows())
            return;

        _logger.LogError(WindowsOffWindowsMessage);
        throw new PlatformNotSupportedException(WindowsOffWindowsMessage);
    }

    /// <summary>
    /// Installs <paramref name="customCredentialManager"/>. The same reference is left unchanged and does not call native code.
    /// The current manager changes only after native configuration returns <see cref="TokenCacheStatus.Ok"/>.
    /// </summary>
    /// <exception cref="SnowflakeDriverException">
    /// <see cref="SFError.INTERNAL_ERROR"/> when <paramref name="customCredentialManager"/> is null or native configuration fails.
    /// A failed configuration leaves the current manager in place.
    /// </exception>
    /// <exception cref="PlatformNotSupportedException"><paramref name="customCredentialManager"/> is the file store and the process is running on Windows.</exception>
    internal void SetCredentialManager(ISnowflakeCredentialManager? customCredentialManager)
    {
        if (customCredentialManager is null)
        {
            throw new SnowflakeDriverException(
                SFError.INTERNAL_ERROR,
                null,
                "Credential manager cannot be null. If you want to use the default credential manager, please call the UseDefaultCredentialManager method.");
        }

        if (ReferenceEquals(customCredentialManager, SfCoreManagedCredentialManager.FileInstance))
            EnsureFileStoreIsSupported();

        var alreadySet = false;
        var installed = false;
        var status = TokenCacheStatus.Ok;
        lock (_lock)
        {
            if (ReferenceEquals(Volatile.Read(ref _current), customCredentialManager))
            {
                alreadySet = true;
            }
            else
            {
                status = Configure(customCredentialManager);
                if (status == TokenCacheStatus.Ok)
                {
                    Volatile.Write(ref _current, customCredentialManager);
                    installed = true;
                }
            }
        }

        if (alreadySet)
        {
            _logger.LogInformation("Credential manager is already set to {CredentialManager}", Describe(customCredentialManager));
            return;
        }

        if (!installed)
        {
            _logger.LogError("Token cache configuration failed with native status {TokenCacheStatus}", status);
            throw new SnowflakeDriverException(
                SFError.INTERNAL_ERROR,
                null,
                $"Failed to configure the credential cache (native status {status}). The current credential manager was left unchanged.");
        }

        _logger.LogInformation("Setting the credential manager: {CredentialManager}", Describe(customCredentialManager));
    }

    /// <summary>The manager selected by the last successful <see cref="SetCredentialManager"/>.</summary>
    internal ISnowflakeCredentialManager GetCredentialManager()
    {
        var current = Volatile.Read(ref _current);
        _logger.LogDebug("Using credential manager {CredentialManager}", Describe(current));
        return current;
    }

    private TokenCacheStatus Configure(ISnowflakeCredentialManager manager)
    {
        if (ReferenceEquals(manager, SfCoreManagedCredentialManager.DefaultInstance))
            return _bridge.ConfigureDefault();

        if (ReferenceEquals(manager, SfCoreManagedCredentialManager.FileInstance))
            return _bridge.ConfigureFile();

        // TODO(SNOW-4778076): sf_core keeps these callbacks after the AppDomain that registered them unloads,
        // as it does the managed log and async-response callbacks registered at init.
        return _bridge.ConfigureCustom(manager);
    }

    private static string Describe(ISnowflakeCredentialManager manager)
    {
        if (ReferenceEquals(manager, SfCoreManagedCredentialManager.DefaultInstance))
            return "default";

        if (ReferenceEquals(manager, SfCoreManagedCredentialManager.FileInstance))
            return "file";

        return manager.GetType().Name;
    }
}
