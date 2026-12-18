#if !NETFRAMEWORK
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Snowflake.Data.Interop.Callback;

namespace Snowflake.Data.Interop.TfmDependent;

/// <summary>
/// Builds the callback struct passed to <c>sf_core_token_cache_configure</c>.
/// </summary>
internal static unsafe class TokenCacheNativeCallbacks
{
    /// <summary>
    /// A callback set whose functions are the managed trampolines and whose user data is <paramref name="userData"/>.
    /// </summary>
    internal static SfCoreTokenCacheCallbacks Create(nint userData) => new()
    {
        UserData = (void*)userData,
        Get = &Get,
        Save = &Save,
        Remove = &Remove,
        Free = &Free,
        Release = &Release,
    };

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static uint Get(void* userData, byte* keyPtr, nuint keyLen, byte** outPtr, nuint* outLen) =>
        TokenCacheCallbackProvider.GetCallback(userData, keyPtr, keyLen, outPtr, outLen);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static uint Save(void* userData, byte* keyPtr, nuint keyLen, byte* valPtr, nuint valLen) =>
        TokenCacheCallbackProvider.SaveCallback(userData, keyPtr, keyLen, valPtr, valLen);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static uint Remove(void* userData, byte* keyPtr, nuint keyLen) =>
        TokenCacheCallbackProvider.RemoveCallback(userData, keyPtr, keyLen);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Free(byte* ptr, nuint len) =>
        TokenCacheCallbackProvider.FreeCallback(ptr, len);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Release(void* userData) =>
        TokenCacheCallbackProvider.ReleaseCallback(userData);
}
#endif
