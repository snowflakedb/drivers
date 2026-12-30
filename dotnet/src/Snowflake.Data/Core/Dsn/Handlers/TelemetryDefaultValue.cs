using Snowflake.Data.Interfaces;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Reads a telemetry flush setting the connection string does not set as the process-wide default that
/// <see cref="SessionTelemetryModuleFacade"/> sets, so a value in the connection string takes precedence.
/// </summary>
/// <remarks>
/// The default is read when the connection opens, so changing it never affects a connection that is already open.
/// While no default is set, the parameter has no value and sf_core applies its own default.
/// </remarks>
internal sealed class TelemetryDefaultValue : IDsnParamReadHandler<int?>
{
    private readonly Func<int?> _readDefault;

    private TelemetryDefaultValue(Func<int?> readDefault)
    {
        _readDefault = readDefault;
    }

    public int? OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, int? read) => read ?? _readDefault();

    /// <summary>Creates a handler that reads <see cref="TelemetryFlushDefaults.FlushSize"/> of <paramref name="defaults"/>.</summary>
    internal static TelemetryDefaultValue FlushSize(TelemetryFlushDefaults defaults) => new(() => defaults.FlushSize);

    /// <summary>Creates a handler that reads <see cref="TelemetryFlushDefaults.FlushIntervalMs"/> of <paramref name="defaults"/>.</summary>
    internal static TelemetryDefaultValue FlushIntervalMs(TelemetryFlushDefaults defaults) => new(() => defaults.FlushIntervalMs);
}
