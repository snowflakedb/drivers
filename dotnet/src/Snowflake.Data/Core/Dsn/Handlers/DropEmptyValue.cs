using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Removes a parameter whose value is empty or whitespace, so it counts as not set.</summary>
internal sealed class DropEmptyValue : IDsnParamWriteHandler
{
    private DropEmptyValue()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static DropEmptyValue Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (store.TryGetValue(context.ParamName, out var value) && string.IsNullOrWhiteSpace(value))
            store.RemoveKey(context.ParamName);
    }
}
