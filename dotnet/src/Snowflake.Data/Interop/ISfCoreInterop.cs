namespace Snowflake.Data.Interop;

/// <summary>
/// Abstraction over the raw sf_core native library calls.
/// </summary>
internal unsafe interface ISfCoreInterop
{
    /// <returns>Whether sf_core runs in troubleshooting mode.</returns>
    bool Initialize();

    nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen);

    ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData);

    void CallProtoCancel(ulong asyncHandle);

    void CallFreeBuffer(byte* buffer, nuint responseLen);

    uint LogEvent(uint level, string message, string loggerName);

    /// <summary>
    /// Installs the process-wide token cache.
    /// </summary>
    /// <param name="kind">
    /// Which cache to install. Values other than the defined kinds are rejected.
    /// <see cref="TokenCacheKind.File"/> is rejected on Windows and leaves the active cache in place.
    /// </param>
    /// <param name="callbacks">
    /// Callback set for <see cref="TokenCacheKind.Custom"/>. Other kinds ignore it, and it may be null.
    /// The native side copies the pointers before returning. A result other than <see cref="TokenCacheStatus.Ok"/>
    /// does not call <see cref="SfCoreTokenCacheCallbacks.Release"/> and leaves the active cache in place.
    /// </param>
    /// <returns>
    /// <see cref="TokenCacheStatus.Ok"/> when the cache was replaced.
    /// <see cref="TokenCacheStatus.InvalidArg"/> when <paramref name="kind"/> or <paramref name="callbacks"/> was rejected.
    /// <see cref="TokenCacheStatus.Error"/> when the native call fails unexpectedly, including a panic.
    /// </returns>
    TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks);
}
