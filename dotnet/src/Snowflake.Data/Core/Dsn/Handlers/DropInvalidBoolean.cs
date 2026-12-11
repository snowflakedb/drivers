using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Removes a boolean parameter whose value is not one <see cref="DsnParser"/> reads as a boolean, and logs a warning, so
/// sf_core applies its default.
/// </summary>
/// <remarks>
/// For backward compatibility, an invalid value does not fail the connection. The accepted values are the ones
/// <see cref="DsnParser"/> reads for every boolean parameter: <c>true</c>, <c>false</c>, <c>1</c>, <c>0</c>, <c>on</c>,
/// and <c>off</c>, in any casing.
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
        if (!store.TryGetValue(context.ParamName, out var value) || DsnParser.Instance.TryParse<bool>(value, out _))
            return;

        store.RemoveKey(context.ParamName);
        context.Logger.InvalidBooleanParameterIgnored(context.ParamName);
    }
}
