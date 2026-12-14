using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Reads a proxy parameter as empty, so it is not sent, unless USEPROXY is <c>true</c>.</summary>
/// <remarks>
/// For backward compatibility, the old driver ignored every proxy key when USEPROXY was not <c>true</c>. Without this,
/// sf_core would use the proxy and send the credentials to it.
/// </remarks>
internal sealed class ProxyOnlyWithUseProxy : IDsnParamReadHandler<string>
{
    private ProxyOnlyWithUseProxy()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static ProxyOnlyWithUseProxy Instance { get; } = new();

    public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read) =>
        IsProxyEnabled(store) ? read : string.Empty;

    /// <summary>Returns whether the caller turned the proxy on with USEPROXY.</summary>
    /// <param name="store">The store to read USEPROXY from.</param>
    /// <returns><see langword="true"/> when USEPROXY reads as <c>true</c>.</returns>
    internal static bool IsProxyEnabled(IReadOnlyDsnParamStore store) =>
        store.TryReadNamed<bool>(DsnParamsRegistry.UseProxyName, out var enabled) && enabled;
}
