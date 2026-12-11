using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Replaces a missing value with <see langword="true"/> when an environment variable supplies the CRL cache removal
/// delay, and with no value otherwise.
/// </summary>
/// <remarks>
/// sf_core removes expired CRL files only after its cache cleanup has started, which it does not by default, so a
/// removal delay from the environment would have no effect without this. A value that is present is left unchanged. The
/// handler returns no value when the connection string sets its own removal delay or when the removal delay handler
/// takes no value from the variable; the cleanup interval is left to sf_core.
/// </remarks>
internal sealed class StartCrlCleanupWithEnvironmentRemovalDelay : IDsnParamReadHandler<bool?>
{
    private readonly EnvironmentDaysInSeconds _removalDelay;
    private readonly string _removalDelayName;

    internal StartCrlCleanupWithEnvironmentRemovalDelay(EnvironmentDaysInSeconds removalDelay, string removalDelayName)
    {
        _removalDelay = removalDelay;
        _removalDelayName = removalDelayName;
    }

    /// <summary>The handler that fills in the removal delay from the environment.</summary>
    internal EnvironmentDaysInSeconds RemovalDelay => _removalDelay;

    public bool? OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, bool? read)
    {
        if (read is not null)
            return read;

        if (store.TryGetValue(_removalDelayName, out var written) && !string.IsNullOrWhiteSpace(written))
            return null;

        return _removalDelay.SuppliesValue() ? true : null;
    }
}
