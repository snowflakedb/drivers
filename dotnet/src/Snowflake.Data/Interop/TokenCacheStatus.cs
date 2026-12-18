namespace Snowflake.Data.Interop;

/// <summary>
/// Status returned by <c>sf_core_token_cache_configure</c> and by the token-cache callbacks.
/// </summary>
internal enum TokenCacheStatus : uint
{
    /// <summary>The call completed.</summary>
    Ok = 0,

    /// <summary>No credential is stored for the key.</summary>
    NotFound = 1,

    /// <summary>The callback failed, or the native call failed unexpectedly.</summary>
    Error = 2,

    /// <summary>The kind or the callback struct was rejected. The active cache is unchanged.</summary>
    InvalidArg = 3,
}
