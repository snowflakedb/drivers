namespace Snowflake.Data.Telemetry;

/// <summary>
/// Sets when the driver sends the telemetry it has buffered for a connection. A setting applies to connections opened
/// after it is made, and a connection string that sets <c>telemetry_flush_size</c> or <c>telemetry_flush_interval_ms</c>
/// takes precedence over it.
/// </summary>
public static class SessionTelemetryModuleFacade
{
    /// <summary>
    /// Sets the number of buffered telemetry records of a connection that triggers a flush. The default is 100.
    /// </summary>
    /// <remarks>
    /// A record is one activity, however many events it has.
    /// </remarks>
    /// <param name="flushSize">The number of records, from 1 to 10000.</param>
    /// <exception cref="ArgumentException"><paramref name="flushSize"/> is not from 1 to 10000.</exception>
    public static void SetFlushSize(int flushSize) => TelemetryFlushDefaults.Shared.SetFlushSize(flushSize);

    /// <summary>
    /// Sets how often a connection flushes its buffered telemetry while it stays open. The default is 60000 ms.
    /// </summary>
    /// <param name="flushIntervalInMilliseconds">The interval in milliseconds, from 1000 to 86400000.</param>
    /// <exception cref="ArgumentException"><paramref name="flushIntervalInMilliseconds"/> is not from 1000 to 86400000.</exception>
    public static void SetFlushInterval(int flushIntervalInMilliseconds) =>
        TelemetryFlushDefaults.Shared.SetFlushInterval(flushIntervalInMilliseconds);
}
