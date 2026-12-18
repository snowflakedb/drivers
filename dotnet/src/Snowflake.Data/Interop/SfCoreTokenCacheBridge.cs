using System.Runtime.InteropServices;
using Snowflake.Data.Client;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Interop.TfmDependent;

namespace Snowflake.Data.Interop;

/// <summary>
/// Installs the process-wide sf_core token cache through <see cref="ISfCoreInterop"/>.
/// </summary>
internal sealed class SfCoreTokenCacheBridge
{
    private readonly ISfCoreInterop _interop;

    /// <summary>Calls <c>sf_core_token_cache_configure</c> through <paramref name="interop"/>.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="interop"/> is null.</exception>
    internal SfCoreTokenCacheBridge(ISfCoreInterop interop)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(interop, nameof(interop));
        _interop = interop;
    }

    /// <summary>Installs the platform keyring cache.</summary>
    /// <returns>The native status. <see cref="TokenCacheStatus.Ok"/> means the cache was replaced.</returns>
    internal TokenCacheStatus ConfigureDefault() => ConfigureKind(TokenCacheKind.Default);

    /// <summary>
    /// Installs the file cache. On Windows the native library rejects the kind and leaves the active cache in place.
    /// </summary>
    /// <returns>The native status.</returns>
    internal TokenCacheStatus ConfigureFile() => ConfigureKind(TokenCacheKind.File);

    /// <summary>
    /// Installs <paramref name="manager"/> as the custom cache.
    /// The manager stays reachable until a later successful configure replaces it and the native release callback runs.
    /// A result other than <see cref="TokenCacheStatus.Ok"/>, or an exception from configure, frees that root before the caller observes the failure and leaves the active cache in place.
    /// </summary>
    /// <exception cref="ArgumentNullException"><paramref name="manager"/> is null.</exception>
    /// <returns>The native status.</returns>
    internal TokenCacheStatus ConfigureCustom(ISnowflakeCredentialManager manager)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(manager, nameof(manager));
        var handle = GCHandle.Alloc(manager);
        var transferred = false;
        try
        {
            var callbacks = TokenCacheNativeCallbacks.Create(GCHandle.ToIntPtr(handle));
            var status = ConfigureCallbacks(callbacks);
            transferred = status == TokenCacheStatus.Ok;
            return status;
        }
        finally
        {
            if (!transferred)
                handle.Free();
        }
    }

    private unsafe TokenCacheStatus ConfigureKind(TokenCacheKind kind) =>
        _interop.ConfigureTokenCache(kind, null);

    private unsafe TokenCacheStatus ConfigureCallbacks(SfCoreTokenCacheCallbacks callbacks) =>
        _interop.ConfigureTokenCache(TokenCacheKind.Custom, &callbacks);
}
