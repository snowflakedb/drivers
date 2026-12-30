#if NETFRAMEWORK
using System.Runtime.InteropServices;
using Snowflake.Data.Interop.Callback;

namespace Snowflake.Data.Interop.TfmDependent;

internal unsafe class SfCoreNativeMethods : ISfCoreInterop
{
    private const string LibName = "sf_core";

    /// <summary>
    /// Rooted static delegates — must not be GC'd while native code holds the function pointers. Static fields live for the process lifetime, which is exactly the required scope.
    /// </summary>
    private static readonly LogCallbackDelegate LogCallbackDelegateInstance = LogCallbackProvider.LogCallback;
    private static readonly nint LogCallbackPtr = Marshal.GetFunctionPointerForDelegate(LogCallbackDelegateInstance);
    private static readonly ResponseCallbackDelegate ResponseCallbackDelegateInstance = ProtoAsyncCallbackProvider.ResponseCallback;
    private static readonly nint ResponseCallbackPtr = Marshal.GetFunctionPointerForDelegate(ResponseCallbackDelegateInstance);
    private static readonly SpanCallbackDelegate SpanCallbackDelegateInstance = SpanCallbackProvider.SpanCallback;
    private static readonly nint SpanCallbackPtr = Marshal.GetFunctionPointerForDelegate(SpanCallbackDelegateInstance);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void ResponseCallbackDelegate(void* userDataPointer, nuint status, nuint ptr, nuint len);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint LogCallbackDelegate(uint level, byte* message, byte* filename, uint line, byte* function, byte* loggerName);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void SpanCallbackDelegate(byte* payload, nuint len);

    public static ISfCoreInterop Instance { get; } = new SfCoreNativeMethods();

    [DllImport(LibName, EntryPoint = "sf_core_init_dotnet", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern SfCoreInitResult sf_core_init_dotnet(nint callback, nint spanCallback);

    [DllImport(LibName, EntryPoint = "sf_core_api_call_proto", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern nuint sf_core_api_call_proto(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string api,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string method,
        byte* request,
        nuint requestLen,
        byte** response,
        nuint* responseLen);

    [DllImport(LibName, EntryPoint = "sf_core_api_call_proto_async", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern ulong sf_core_api_call_proto_async(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string api,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string method,
        byte* request,
        nuint requestLen,
        nint callback,
        void* userData);

    [DllImport(LibName, EntryPoint = "sf_core_free_buffer", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern void sf_core_free_buffer(byte* buffer, nuint len);

    [DllImport(LibName, EntryPoint = "sf_core_api_cancel", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern void sf_core_api_cancel(ulong asyncHandle);

    [DllImport(LibName, EntryPoint = "sf_core_log_event", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    public static extern uint sf_core_log_event(
        uint level,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string message,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string file,
        uint line,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string function,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string loggerName);

    public bool Initialize()
    {
        SfCoreLibraryLoader.Instance.Register();
        var result = sf_core_init_dotnet(LogCallbackPtr, SpanCallbackPtr);

        if (result.Status != 0)
            throw new InvalidOperationException($"sf_core_init_dotnet failed with code {result.Status}. Check stderr for details.");

        return result.TroubleshootingEnabled != 0;
    }

    public nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen) => sf_core_api_call_proto(api, method, request, requestLen, response, responseLen);

    public ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData) => sf_core_api_call_proto_async(api, method, request, requestLen, ResponseCallbackPtr, userData);

    public void CallProtoCancel(ulong asyncHandle) => sf_core_api_cancel(asyncHandle);

    public void CallFreeBuffer(byte* buffer, nuint responseLen) => sf_core_free_buffer(buffer, responseLen);

    public uint LogEvent(uint level, string message, string loggerName) =>
        sf_core_log_event(level, message, "", 0, "", loggerName);

    public TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks) =>
        (TokenCacheStatus)sf_core_token_cache_configure((uint)kind, (void*)callbacks);

    [DllImport(LibName, EntryPoint = "sf_core_token_cache_configure", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_core_token_cache_configure(uint kind, void* callbacks);
}
#endif
