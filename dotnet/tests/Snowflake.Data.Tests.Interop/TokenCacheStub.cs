using System.Text;
using Snowflake.Data.Interop;
using Snowflake.Data.Tests.Interop.Compatibility;

namespace Snowflake.Data.Tests.Interop;

/// <summary>
/// <see cref="Dispatch"/> is the stub's return. <see cref="Callback"/> is the status the managed callback returned.
/// The stub leaves the callback status unwritten when <see cref="Dispatch"/> is not <see cref="TokenCacheStatus.Ok"/>;
/// <see cref="Callback"/> is then <see cref="TokenCacheStatus.Ok"/> only because the slot was zeroed.
/// </summary>
internal readonly struct TokenCacheOpResult
{
    /// <summary>The stub export's return status.</summary>
    internal readonly TokenCacheStatus Dispatch;

    /// <summary>
    /// The status the managed callback returned, or <see cref="TokenCacheStatus.Ok"/> when the stub did not write it.
    /// </summary>
    internal readonly TokenCacheStatus Callback;

    /// <summary>The token copied from a get, or null when the stub wrote no buffer.</summary>
    internal readonly string? Token;

    /// <summary>Records one stub operation.</summary>
    internal TokenCacheOpResult(TokenCacheStatus dispatch, TokenCacheStatus callback, string? token)
    {
        Dispatch = dispatch;
        Callback = callback;
        Token = token;
    }
}

/// <summary>Result of <c>sf_stub_token_cache_invoke_concurrent</c>.</summary>
internal readonly struct TokenCacheConcurrentResult
{
    /// <summary>The stub export's return status.</summary>
    internal readonly TokenCacheStatus Dispatch;

    /// <summary>Threads whose callback returned <see cref="TokenCacheStatus.Ok"/>.</summary>
    internal readonly uint OkCount;

    /// <summary>Threads whose callback returned another status, or that failed to start.</summary>
    internal readonly uint ErrorCount;

    /// <summary>Records the stub's dispatch status and the per-thread counts.</summary>
    internal TokenCacheConcurrentResult(TokenCacheStatus dispatch, uint okCount, uint errorCount)
    {
        Dispatch = dispatch;
        OkCount = okCount;
        ErrorCount = errorCount;
    }
}

/// <summary>
/// Calls the token-cache exports of the sf_core stub.
/// </summary>
/// <remarks>
/// Bindings use <see cref="StubLibraryNames.TransportCopy"/> so they hit the same loaded module as
/// <see cref="ISfCoreInterop.ConfigureTokenCache"/>. On .NET Framework the stub is loaded twice, and the
/// <c>sf_core_stub</c> copy does not share this state.
/// Operation values are <see cref="GetOperation"/>, <see cref="SaveOperation"/>, and <see cref="RemoveOperation"/>.
/// </remarks>
internal static unsafe class TokenCacheStub
{
    /// <summary>1. The stub's get operation.</summary>
    internal const uint GetOperation = 1;

    /// <summary>2. The stub's save operation.</summary>
    internal const uint SaveOperation = 2;

    /// <summary>3. The stub's remove operation.</summary>
    internal const uint RemoveOperation = 3;

    private const string Lib = StubLibraryNames.TransportCopy;

    /// <summary>Passes <paramref name="kind"/> through <see cref="ISfCoreInterop.ConfigureTokenCache"/> with a null callback pointer.</summary>
    internal static TokenCacheStatus ConfigureKind(TokenCacheKind kind) =>
        SfCoreInteropProvider.SfCore.ConfigureTokenCache(kind, null);

    /// <summary>Custom kind with a null callback pointer. The native side rejects it and does not call release.</summary>
    internal static TokenCacheStatus ConfigureNullCallbacks() => ConfigureKind(TokenCacheKind.Custom);

    /// <summary>Custom kind with a zeroed callback struct. The native side rejects it and does not call release.</summary>
    internal static TokenCacheStatus ConfigureZeroed()
    {
        SfCoreTokenCacheCallbacks callbacks = default;
        return SfCoreInteropProvider.SfCore.ConfigureTokenCache(TokenCacheKind.Custom, &callbacks);
    }

    /// <summary>Invokes get on the calling thread.</summary>
    internal static TokenCacheOpResult Get(string key) => Invoke(GetOperation, key, null, foreign: false);

    /// <summary>Invokes get with the raw key bytes, including sequences that are not UTF-8.</summary>
    internal static TokenCacheOpResult GetRaw(byte[] key)
    {
        byte* outPtr = null;
        nuint outLen = 0;
        uint callback = 0;
        uint dispatch;
        fixed (byte* keyPtr = key)
            dispatch = sf_stub_token_cache_get(keyPtr, (nuint)key.Length, &outPtr, &outLen, &callback);

        return new TokenCacheOpResult((TokenCacheStatus)dispatch, (TokenCacheStatus)callback, CopyToken(outPtr, outLen));
    }

    /// <summary>Invokes save on the calling thread.</summary>
    internal static TokenCacheOpResult Save(string key, string value) => Invoke(SaveOperation, key, value, foreign: false);

    /// <summary>Invokes remove on the calling thread.</summary>
    internal static TokenCacheOpResult Remove(string key) => Invoke(RemoveOperation, key, null, foreign: false);

    /// <summary>Invokes <paramref name="op"/> on a native thread the runtime has not entered before.</summary>
    internal static TokenCacheOpResult Foreign(uint op, string key, string? value) => Invoke(op, key, value, foreign: true);

    /// <summary>Live response buffers in the stub module these exports are bound to.</summary>
    internal static long LeakedBuffers() => sf_stub_leaked_alloc_count();

    /// <summary>Runs <paramref name="op"/> on <paramref name="threadCount"/> native threads at once.</summary>
    internal static TokenCacheConcurrentResult Concurrent(uint threadCount, uint op, string key, string? value)
    {
        var keyBytes = Encoding.UTF8.GetBytes(key);
        var valueBytes = Encoding.UTF8.GetBytes(value ?? string.Empty);
        uint ok = 0;
        uint err = 0;
        uint dispatch;
        fixed (byte* keyPtr = keyBytes)
        fixed (byte* valuePtr = valueBytes)
        {
            dispatch = sf_stub_token_cache_invoke_concurrent(
                threadCount,
                op,
                keyPtr,
                (nuint)keyBytes.Length,
                valuePtr,
                (nuint)valueBytes.Length,
                &ok,
                &err);
        }

        return new TokenCacheConcurrentResult((TokenCacheStatus)dispatch, ok, err);
    }

    private static TokenCacheOpResult Invoke(uint op, string key, string? value, bool foreign)
    {
        var keyBytes = Encoding.UTF8.GetBytes(key);
        var valueBytes = Encoding.UTF8.GetBytes(value ?? string.Empty);
        byte* outPtr = null;
        nuint outLen = 0;
        uint callback = 0;
        uint dispatch;
        fixed (byte* keyPtr = keyBytes)
        fixed (byte* valuePtr = valueBytes)
        {
            var keyLen = (nuint)keyBytes.Length;
            var valueLen = (nuint)valueBytes.Length;
            if (foreign)
            {
                dispatch = sf_stub_token_cache_invoke_on_foreign_thread(
                    op,
                    keyPtr,
                    keyLen,
                    valuePtr,
                    valueLen,
                    op == GetOperation ? &outPtr : null,
                    op == GetOperation ? &outLen : null,
                    &callback);
            }
            else if (op == GetOperation)
            {
                dispatch = sf_stub_token_cache_get(keyPtr, keyLen, &outPtr, &outLen, &callback);
            }
            else if (op == SaveOperation)
            {
                dispatch = sf_stub_token_cache_save(keyPtr, keyLen, valuePtr, valueLen, &callback);
            }
            else
            {
                dispatch = sf_stub_token_cache_remove(keyPtr, keyLen, &callback);
            }
        }

        return new TokenCacheOpResult((TokenCacheStatus)dispatch, (TokenCacheStatus)callback, CopyToken(outPtr, outLen));
    }

    private static string? CopyToken(byte* ptr, nuint len)
    {
        if (ptr == null || len == 0)
            return null;

        try
        {
            if (len > int.MaxValue)
                throw new NotSupportedException($"Token buffer is {len} bytes, which exceeds {int.MaxValue}.");

            var length = (int)len;
            var bytes = new byte[length];
            Marshal.Copy((nint)ptr, bytes, 0, length);
            return Encoding.UTF8.GetString(bytes);
        }
        finally
        {
            sf_core_free_buffer(ptr, len);
        }
    }

    [DllImport(Lib, EntryPoint = "sf_stub_token_cache_get", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_stub_token_cache_get(byte* key, nuint keyLen, byte** outPtr, nuint* outLen, uint* outCbStatus);

    [DllImport(Lib, EntryPoint = "sf_stub_token_cache_save", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_stub_token_cache_save(byte* key, nuint keyLen, byte* val, nuint valLen, uint* outCbStatus);

    [DllImport(Lib, EntryPoint = "sf_stub_token_cache_remove", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_stub_token_cache_remove(byte* key, nuint keyLen, uint* outCbStatus);

    [DllImport(Lib, EntryPoint = "sf_stub_token_cache_invoke_on_foreign_thread", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_stub_token_cache_invoke_on_foreign_thread(
        uint op,
        byte* key,
        nuint keyLen,
        byte* val,
        nuint valLen,
        byte** outPtr,
        nuint* outLen,
        uint* outCbStatus);

    [DllImport(Lib, EntryPoint = "sf_stub_token_cache_invoke_concurrent", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern uint sf_stub_token_cache_invoke_concurrent(
        uint threadCount,
        uint op,
        byte* key,
        nuint keyLen,
        byte* val,
        nuint valLen,
        uint* outOkCount,
        uint* outErrCount);

    [DllImport(Lib, EntryPoint = "sf_core_free_buffer", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern void sf_core_free_buffer(byte* buffer, nuint len);

    [DllImport(Lib, EntryPoint = "sf_stub_leaked_alloc_count", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories | DllImportSearchPath.AssemblyDirectory)]
    private static extern long sf_stub_leaked_alloc_count();
}

/// <summary>
/// <see cref="ISfCoreInterop"/> that rejects every configure and retains no callback state.
/// </summary>
internal sealed unsafe class RejectingTokenCacheInterop : ISfCoreInterop
{
    /// <summary>The kind passed to the last <see cref="ConfigureTokenCache"/> call.</summary>
    public TokenCacheKind Kind { get; private set; }

    /// <summary>The user-data pointer passed to the last <see cref="ConfigureTokenCache"/> call, or zero when the struct was null.</summary>
    public nint UserData { get; private set; }

    /// <summary>Records the arguments and returns <see cref="TokenCacheStatus.InvalidArg"/>.</summary>
    public TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks)
    {
        Kind = kind;
        UserData = callbacks == null ? default : (nint)callbacks->UserData;
        return TokenCacheStatus.InvalidArg;
    }

    /// <summary>Not used.</summary>
    public bool Initialize() => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen) =>
        throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData) =>
        throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public void CallProtoCancel(ulong asyncHandle) => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public void CallFreeBuffer(byte* buffer, nuint responseLen) => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public uint LogEvent(uint level, string message, string loggerName) => throw new NotSupportedException();
}

/// <summary>
/// <see cref="ISfCoreInterop"/> whose <see cref="ConfigureTokenCache"/> throws before retaining callback state.
/// </summary>
internal sealed unsafe class ThrowingConfigureInterop : ISfCoreInterop
{
    /// <summary>Throws <see cref="InvalidOperationException"/>.</summary>
    public TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks) =>
        throw new InvalidOperationException("configure failed");

    /// <summary>Not used.</summary>
    public bool Initialize() => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen) =>
        throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData) =>
        throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public void CallProtoCancel(ulong asyncHandle) => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public void CallFreeBuffer(byte* buffer, nuint responseLen) => throw new NotSupportedException();

    /// <summary>Not used.</summary>
    public uint LogEvent(uint level, string message, string loggerName) => throw new NotSupportedException();
}
