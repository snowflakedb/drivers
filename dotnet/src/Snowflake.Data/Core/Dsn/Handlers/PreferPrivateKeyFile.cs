using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Removes PRIVATE_KEY when PRIVATE_KEY_FILE is also set, and logs a warning.
/// </summary>
/// <remarks>
/// For backward compatibility, the key is read from the file when both are set; sf_core rejects a connection that sets
/// both. The handler runs when either parameter is written, so the outcome does not depend on their order.
/// </remarks>
internal sealed class PreferPrivateKeyFile : IDsnParamWriteHandler
{
    private PreferPrivateKeyFile()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static PreferPrivateKeyFile Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        var fileName = DsnParamsRegistry.PrivateKeyFile.Name;
        var keyName = DsnParamsRegistry.PrivateKey.Name;
        if (!store.TryGetValue(fileName, out var file) || file.Length == 0 || !store.TryGetValue(keyName, out _))
            return;

        store.RemoveKey(keyName);
        context.Logger.PrivateKeyIgnoredForFile(fileName, keyName);
    }
}
