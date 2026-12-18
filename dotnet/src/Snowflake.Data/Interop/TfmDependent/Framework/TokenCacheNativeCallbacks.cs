#if NETFRAMEWORK
using System.Runtime.InteropServices;
using Snowflake.Data.Interop.Callback;

namespace Snowflake.Data.Interop.TfmDependent;

/// <summary>
/// Builds the callback struct passed to <c>sf_core_token_cache_configure</c>.
/// </summary>
/// <remarks>
/// The delegates are rooted for the process lifetime. Native code keeps the function pointers
/// after <see cref="Create"/> returns, and a collected delegate would leave those pointers dangling.
/// </remarks>
internal static unsafe class TokenCacheNativeCallbacks
{
    private static readonly GetDelegate GetCallback = TokenCacheCallbackProvider.GetCallback;
    private static readonly SaveDelegate SaveCallback = TokenCacheCallbackProvider.SaveCallback;
    private static readonly RemoveDelegate RemoveCallback = TokenCacheCallbackProvider.RemoveCallback;
    private static readonly FreeDelegate FreeCallback = TokenCacheCallbackProvider.FreeCallback;
    private static readonly ReleaseDelegate ReleaseCallback = TokenCacheCallbackProvider.ReleaseCallback;

    private static readonly nint GetPointer = Marshal.GetFunctionPointerForDelegate(GetCallback);
    private static readonly nint SavePointer = Marshal.GetFunctionPointerForDelegate(SaveCallback);
    private static readonly nint RemovePointer = Marshal.GetFunctionPointerForDelegate(RemoveCallback);
    private static readonly nint FreePointer = Marshal.GetFunctionPointerForDelegate(FreeCallback);
    private static readonly nint ReleasePointer = Marshal.GetFunctionPointerForDelegate(ReleaseCallback);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint GetDelegate(void* userData, byte* keyPtr, nuint keyLen, byte** outPtr, nuint* outLen);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint SaveDelegate(void* userData, byte* keyPtr, nuint keyLen, byte* valPtr, nuint valLen);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint RemoveDelegate(void* userData, byte* keyPtr, nuint keyLen);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void FreeDelegate(byte* ptr, nuint len);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void ReleaseDelegate(void* userData);

    /// <summary>
    /// A callback set whose functions are the managed trampolines and whose user data is <paramref name="userData"/>.
    /// </summary>
    internal static SfCoreTokenCacheCallbacks Create(nint userData) => new()
    {
        UserData = (void*)userData,
        Get = (delegate* unmanaged[Cdecl]<void*, byte*, nuint, byte**, nuint*, uint>)GetPointer,
        Save = (delegate* unmanaged[Cdecl]<void*, byte*, nuint, byte*, nuint, uint>)SavePointer,
        Remove = (delegate* unmanaged[Cdecl]<void*, byte*, nuint, uint>)RemovePointer,
        Free = (delegate* unmanaged[Cdecl]<byte*, nuint, void>)FreePointer,
        Release = (delegate* unmanaged[Cdecl]<void*, void>)ReleasePointer,
    };
}
#endif
