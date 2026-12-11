using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Adds 404 to RETRY_EXTRA_STATUS_CODES when FORCERETRYON404 is <c>true</c>.</summary>
/// <remarks>
/// The handler runs when either parameter is written, so the outcome does not depend on their order. A value that
/// does not parse as a boolean adds nothing; resolving the connection string reports it.
/// </remarks>
internal sealed class ForceRetryOn404 : IDsnParamWriteHandler
{
    private const string NotFound = "404";

    private ForceRetryOn404()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static ForceRetryOn404 Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(DsnParamsRegistry.ForceRetryOn404Name, out var raw)
            || !DsnParser.Instance.TryParse<bool>(raw, out var forced)
            || !forced)
            return;

        var key = DsnParamsRegistry.RetryExtraStatusCodesName;
        if (!store.TryGetValue(key, out var codes) || codes.Trim().Length == 0)
        {
            store.SetValue(key, NotFound);
            return;
        }

        var listed = codes.Split(',').Any(code => code.Trim() == NotFound);
        if (!listed)
            store.SetValue(key, codes + "," + NotFound);
    }
}
