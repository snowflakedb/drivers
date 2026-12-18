namespace Snowflake.Data.Interop;

/// <summary>
/// Kind argument of <c>sf_core_token_cache_configure</c>.
/// </summary>
internal enum TokenCacheKind : uint
{
    /// <summary>The platform keyring.</summary>
    Default = 0,

    /// <summary>The file cache. The native library rejects this kind on Windows.</summary>
    File = 1,

    /// <summary>Callbacks supplied with the configure call.</summary>
    Custom = 2,
}
