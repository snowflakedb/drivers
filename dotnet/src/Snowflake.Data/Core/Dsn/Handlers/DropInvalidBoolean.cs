using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Removes a boolean parameter whose value is not <c>true</c> or <c>false</c> in any casing, and logs a warning, so
/// sf_core applies its default.
/// </summary>
/// <remarks>
/// For backward compatibility, an invalid value does not fail the connection. Values sf_core would read as booleans,
/// such as <c>1</c> or <c>on</c>, are removed as well. Surrounding whitespace is expected to be trimmed already.
/// </remarks>
internal sealed class DropInvalidBoolean : IDsnParamWriteHandler
{
    private DropInvalidBoolean()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static DropInvalidBoolean Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(context.ParamName, out var value) || bool.TryParse(value, out _))
            return;

        store.RemoveKey(context.ParamName);
        context.Logger.InvalidBooleanParameterIgnored(context.ParamName);
    }
}
