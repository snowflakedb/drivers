using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Reads <c>client_telemetry_optin</c> as <c>CLIENT_TELEMETRY_ENABLED</c> when the connection string sets the latter, so
/// that parameter wins whichever of the two keys is written first.
/// </summary>
internal sealed class OptinFromClientTelemetryEnabled : IDsnParamReadHandler<bool?>
{
    private OptinFromClientTelemetryEnabled()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static OptinFromClientTelemetryEnabled Instance { get; } = new();

    public bool? OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, bool? read) =>
        store.TryReadNamed(DsnParamsRegistry.ClientTelemetryEnabledName, out bool? enabled) && enabled is not null
            ? enabled
            : read;
}
