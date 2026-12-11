using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Logs a warning when the scheme or protocol is not <c>https</c>, unless <c>SSL</c> is set, which sf_core reads in
/// preference. The value is not changed.
/// </summary>
/// <remarks>For backward compatibility, the comparison is case-sensitive, so <c>HTTPS</c> is also reported.</remarks>
internal sealed class WarnInsecureScheme : IDsnParamReadHandler<string>
{
    private WarnInsecureScheme()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static WarnInsecureScheme Instance { get; } = new();

    public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read)
    {
        if (!string.IsNullOrEmpty(read) && read != "https" && !IsSet(store, DsnParamsRegistry.SslName))
            context.Logger.InsecureScheme(context.ParamName);

        return read;
    }

    private static bool IsSet(IReadOnlyDsnParamStore store, string name) =>
        store.TryGetValue(name, out var raw) && raw.Length != 0;
}
