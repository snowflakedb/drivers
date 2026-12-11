using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Reads RETRY_MAX_ATTEMPTS from DISABLERETRY and MAXHTTPRETRIES when the caller set them.</summary>
/// <remarks>
/// For backward compatibility, the old driver counted retries after the first attempt, and sf_core counts attempts.
/// DISABLERETRY set to <c>true</c> reads as one attempt. Otherwise a RETRY_MAX_ATTEMPTS the caller set is used as
/// given, and MAXHTTPRETRIES, read through its own read handlers, reads as one attempt more than its value, capped at
/// <see cref="int.MaxValue"/>; zero and negative values read as <see cref="int.MaxValue"/> attempts, because sf_core
/// has no unlimited setting. When the caller set none of them the value is the default of RETRY_MAX_ATTEMPTS.
/// </remarks>
internal sealed class AttemptsFromLegacyRetryKeys : IDsnParamReadHandler<int>
{
    private AttemptsFromLegacyRetryKeys()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static AttemptsFromLegacyRetryKeys Instance { get; } = new();

    public int OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, int read)
    {
        if (IsSet(store, DsnParamsRegistry.DisableRetryName)
            && store.TryReadNamed<bool>(DsnParamsRegistry.DisableRetryName, out var disabled)
            && disabled)
            return 1;

        if (IsSet(store, context.ParamName))
            return read;

        if (IsSet(store, DsnParamsRegistry.MaxHttpRetriesName)
            && store.TryReadNamed<int>(DsnParamsRegistry.MaxHttpRetriesName, out var retries))
            return retries <= 0 || retries == int.MaxValue ? int.MaxValue : retries + 1;

        return read;
    }

    private static bool IsSet(IReadOnlyDsnParamStore store, string name) =>
        store.TryGetValue(name, out var raw) && raw.Length != 0;
}
