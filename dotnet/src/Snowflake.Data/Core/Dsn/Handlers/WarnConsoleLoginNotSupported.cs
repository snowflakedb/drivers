using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Logs a warning when the console login flow is requested by setting the parameter to <c>false</c>; the value is not
/// changed.
/// </summary>
internal sealed class WarnConsoleLoginNotSupported : IDsnParamReadHandler<string>
{
    private WarnConsoleLoginNotSupported()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static WarnConsoleLoginNotSupported Instance { get; } = new();

    public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read)
    {
        if (!string.IsNullOrEmpty(read) && DsnParser.Instance.TryParse<bool>(read, out var disabled) && !disabled)
            context.Logger.ConsoleLoginNotSupported(context.ParamName);

        return read;
    }
}
