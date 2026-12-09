using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Upper-cases a parameter's value with the invariant culture.</summary>
internal sealed class UpperCaseValue : IDsnParamWriteHandler
{
    private UpperCaseValue()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static UpperCaseValue Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(context.ParamName, out var value))
            return;

        var upper = value.ToUpperInvariant();
        if (upper != value)
            store.SetValue(context.ParamName, upper);
    }
}
