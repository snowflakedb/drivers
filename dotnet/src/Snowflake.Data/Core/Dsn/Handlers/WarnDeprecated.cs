using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Logs a warning when a deprecated parameter is set to a non-empty value, naming the parameter that replaces it.</summary>
/// <remarks>
/// The read value passes through unchanged. A read-only store runs the handler once, and <see cref="DsnHandler.Resolve"/>
/// reads every parameter while validating, so the warning is logged once per resolve rather than each time the key is
/// written.
/// </remarks>
/// <typeparam name="T">The type the parameter is read as.</typeparam>
internal sealed class WarnDeprecated<T> : IDsnParamReadHandler<T>
{
    private readonly string _replacement;

    /// <summary>Creates a handler that names <paramref name="replacement"/> in its warning.</summary>
    internal WarnDeprecated(string replacement)
    {
        _replacement = replacement;
    }

    public T OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, T read)
    {
        if (store.TryGetValue(context.ParamName, out var raw) && raw.Length != 0)
            context.Logger.DeprecatedParameter(context.ParamName, _replacement);

        return read;
    }
}
