using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Removes surrounding whitespace from a value, so the value written is the one the rules compare.</summary>
internal sealed class TrimValue : IDsnParamWriteHandler
{
    private TrimValue()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static TrimValue Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(context.ParamName, out var value))
            return;

        var trimmed = value.Trim();
        if (trimmed != value)
            store.SetValue(context.ParamName, trimmed);
    }
}
