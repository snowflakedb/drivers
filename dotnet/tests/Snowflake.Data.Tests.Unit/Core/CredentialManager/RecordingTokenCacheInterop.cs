using Snowflake.Data.Interop;

namespace Snowflake.Data.Tests.Core.CredentialManager;

/// <summary>
/// Records <see cref="ISfCoreInterop.ConfigureTokenCache"/> and leaves every other call unimplemented.
/// A successful custom configure does not run the native release callback, so that registration's handle stays allocated.
/// </summary>
internal sealed unsafe class RecordingTokenCacheInterop : ISfCoreInterop
{
    private readonly object _gate = new();
    private readonly List<TokenCacheKind> _kinds = [];
    private TokenCacheStatus _status = TokenCacheStatus.Ok;

    /// <summary>The status the next <see cref="ConfigureTokenCache"/> call returns.</summary>
    public void SetStatus(TokenCacheStatus status)
    {
        lock (_gate)
            _status = status;
    }

    /// <summary>Kinds passed to <see cref="ConfigureTokenCache"/>, in call order.</summary>
    public TokenCacheKind[] Kinds()
    {
        lock (_gate)
            return _kinds.ToArray();
    }

    /// <inheritdoc />
    public bool Initialize() => throw new NotSupportedException();

    /// <inheritdoc />
    public nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen) =>
        throw new NotSupportedException();

    /// <inheritdoc />
    public ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData) =>
        throw new NotSupportedException();

    /// <inheritdoc />
    public void CallProtoCancel(ulong asyncHandle) => throw new NotSupportedException();

    /// <inheritdoc />
    public void CallFreeBuffer(byte* buffer, nuint responseLen) => throw new NotSupportedException();

    /// <inheritdoc />
    public uint LogEvent(uint level, string message, string loggerName) => throw new NotSupportedException();

    /// <summary>Records <paramref name="kind"/> and returns the status set by <see cref="SetStatus"/>.</summary>
    public TokenCacheStatus ConfigureTokenCache(TokenCacheKind kind, SfCoreTokenCacheCallbacks* callbacks)
    {
        lock (_gate)
        {
            _kinds.Add(kind);
            return _status;
        }
    }
}
