using System.Runtime.InteropServices;

namespace Snowflake.Data.Interop;

/// <summary>
/// Blittable callback set for <c>sf_core_token_cache_configure</c>.
/// Six pointer-sized fields, in the same order as the native struct.
/// </summary>
/// <remarks>
/// The native side copies the pointers before it returns. A status other than
/// <see cref="TokenCacheStatus.Ok"/> does not call <see cref="Release"/> and leaves the active cache in place.
/// The buffer written by <see cref="Get"/> is released with <see cref="Free"/>.
/// </remarks>
[StructLayout(LayoutKind.Sequential)]
internal unsafe struct SfCoreTokenCacheCallbacks
{
    /// <summary>Opaque host pointer passed to every callback. Valid until <see cref="Release"/> returns.</summary>
    public void* UserData;

    /// <summary>
    /// <c>uint (void* user, byte* key, nuint keyLen, byte** outPtr, nuint* outLen)</c>.
    /// On success, <c>outPtr</c> addresses <c>outLen</c> bytes that <see cref="Free"/> releases.
    /// </summary>
    public delegate* unmanaged[Cdecl]<void*, byte*, nuint, byte**, nuint*, uint> Get;

    /// <summary><c>uint (void* user, byte* key, nuint keyLen, byte* val, nuint valLen)</c>.</summary>
    public delegate* unmanaged[Cdecl]<void*, byte*, nuint, byte*, nuint, uint> Save;

    /// <summary><c>uint (void* user, byte* key, nuint keyLen)</c>.</summary>
    public delegate* unmanaged[Cdecl]<void*, byte*, nuint, uint> Remove;

    /// <summary><c>void (byte* ptr, nuint len)</c>. Releases a buffer returned by <see cref="Get"/>.</summary>
    public delegate* unmanaged[Cdecl]<byte*, nuint, void> Free;

    /// <summary><c>void (void* user)</c>. Drops <see cref="UserData"/> after this callback set is replaced.</summary>
    public delegate* unmanaged[Cdecl]<void*, void> Release;
}
