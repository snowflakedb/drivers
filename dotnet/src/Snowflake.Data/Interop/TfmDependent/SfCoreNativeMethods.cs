#if !NETFRAMEWORK
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Snowflake.Data.Interop.Callback;

namespace Snowflake.Data.Interop.TfmDependent;

internal unsafe partial class SfCoreNativeMethods : ISfCoreInterop
{
    private const string LibName = "sf_core";

    public static ISfCoreInterop Instance { get; } = new SfCoreNativeMethods();

    public bool Initialize() => Initialize(SfCoreLibraryLoader.Instance);

    public nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen) => sf_core_api_call_proto(api, method, request, requestLen, response, responseLen);

    public ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData) => sf_core_api_call_proto_async(api, method, request, requestLen, &ResponseCallback, userData);

    public void CallProtoCancel(ulong asyncHandle) => sf_core_api_cancel(asyncHandle);

    public void CallFreeBuffer(byte* buffer, nuint responseLen) => sf_core_free_buffer(buffer, responseLen);

    public uint LogEvent(uint level, string message, string loggerName) =>
        sf_core_log_event(level, message, "", 0, "", loggerName);

    public TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks) =>
        (TokenCacheStatus)sf_core_token_cache_configure((uint)kind, callbacks);

    [LibraryImport(LibName, EntryPoint = "sf_core_init_dotnet")]
    private static partial SfCoreInitResult sf_core_init_dotnet(
        delegate* unmanaged[Cdecl]<uint, byte*, byte*, uint, byte*, byte*, uint> logCallback,
        delegate* unmanaged[Cdecl]<byte*, nuint, void> spanCallback);

    [LibraryImport(LibName, EntryPoint = "sf_core_api_call_proto", StringMarshalling = StringMarshalling.Utf8)]
    private static partial nuint sf_core_api_call_proto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen);

    [LibraryImport(LibName, EntryPoint = "sf_core_api_call_proto_async", StringMarshalling = StringMarshalling.Utf8)]
    private static partial ulong sf_core_api_call_proto_async(string api, string method, byte* request, nuint requestLen, delegate* unmanaged[Cdecl]<void*, nuint, nuint, nuint, void> callback, void* userData);

    [LibraryImport(LibName, EntryPoint = "sf_core_free_buffer")]
    private static partial void sf_core_free_buffer(byte* buffer, nuint len);

    [LibraryImport(LibName, EntryPoint = "sf_core_api_cancel")]
    private static partial void sf_core_api_cancel(ulong asyncHandle);

    [LibraryImport(LibName, EntryPoint = "sf_core_log_event", StringMarshalling = StringMarshalling.Utf8)]
    private static partial uint sf_core_log_event(uint level, string message, string file, uint line, string function, string loggerName);

    [LibraryImport(LibName, EntryPoint = "sf_core_token_cache_configure")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    private static partial uint sf_core_token_cache_configure(uint kind, SfCoreTokenCacheCallbacks* callbacks);

    private static bool Initialize(ISfCoreLibraryLoader loader)
    {
        loader.Register();
        var result = sf_core_init_dotnet(&LogCallback, &SpanCallback);

        if (result.Status != 0)
            throw new InvalidOperationException($"sf_core_init_dotnet failed with code {result.Status}. Check stderr for details.");

        return result.TroubleshootingEnabled != 0;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void ResponseCallback(void* userDataPointer, nuint status, nuint ptr, nuint len) =>
        ProtoAsyncCallbackProvider.ResponseCallback(userDataPointer, status, ptr, len);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static uint LogCallback(uint level, byte* message, byte* filename, uint line, byte* function, byte* loggerName) =>
        LogCallbackProvider.LogCallback(level, message, filename, line, function, loggerName);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void SpanCallback(byte* payload, nuint len) =>
        SpanCallbackProvider.SpanCallback(payload, len);
}
#endif
