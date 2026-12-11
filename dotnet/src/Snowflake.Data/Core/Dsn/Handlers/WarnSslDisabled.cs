using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Logs a warning when <c>SSL</c> is <c>false</c>, which sends the connection over plain http. The value is not changed.</summary>
internal sealed class WarnSslDisabled : IDsnParamReadHandler<string>
{
    private WarnSslDisabled()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static WarnSslDisabled Instance { get; } = new();

    public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read)
    {
        if (!string.IsNullOrEmpty(read) && DsnParser.Instance.TryParse<bool>(read, out var ssl) && !ssl)
            context.Logger.InsecureScheme(context.ParamName);

        return read;
    }
}
