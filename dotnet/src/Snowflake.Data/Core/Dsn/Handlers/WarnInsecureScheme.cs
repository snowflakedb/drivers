using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Logs a warning when the scheme is not <c>https</c>; the value is not changed.</summary>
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
        if (read != "https")
            context.Logger.InsecureScheme(context.ParamName);

        return read;
    }
}
