namespace Snowflake.Data.Telemetry;

/// <summary>
/// The process-wide default for when a connection's buffered telemetry is sent, which
/// <see cref="SessionTelemetryModuleFacade"/> sets. A default reaches the core as the connection option of the same
/// name when a connection opens, unless the connection string sets that option itself, so changing it never affects
/// a connection that is already open.
/// </summary>
/// <remarks>
/// The accepted ranges mirror <c>telemetry_flush_size</c> and <c>telemetry_flush_interval_ms</c> in sf_params_spec,
/// where the core enforces them when a connection opens.
/// </remarks>
internal sealed class TelemetryFlushDefaults
{
    internal const int MaxFlushSize = 10_000;
    internal const int MinFlushIntervalMs = 1_000;
    internal const int MaxFlushIntervalMs = 86_400_000;

    private int _flushSize;
    private int _flushIntervalMs;

    /// <summary>
    /// The defaults <see cref="SessionTelemetryModuleFacade"/> sets, which every connection reads when it opens. It is
    /// process-wide and mutable because the facade's setters are static and have no instance to hold the defaults, so
    /// the static DSN parameters read this one.
    /// </summary>
    internal static TelemetryFlushDefaults Shared { get; } = new();

    /// <summary>The default flush size, or <see langword="null"/> when none is set.</summary>
    internal int? FlushSize => Volatile.Read(ref _flushSize) is var flushSize and not 0 ? flushSize : null;

    /// <summary>The default flush interval in milliseconds, or <see langword="null"/> when none is set.</summary>
    internal int? FlushIntervalMs => Volatile.Read(ref _flushIntervalMs) is var flushIntervalMs and not 0 ? flushIntervalMs : null;

    /// <exception cref="ArgumentException"><paramref name="flushSize"/> is not from 1 to 10000.</exception>
    internal void SetFlushSize(int flushSize)
    {
        if (flushSize is < 1 or > MaxFlushSize)
            throw new ArgumentException($"Flush size must be from 1 to {MaxFlushSize}.", nameof(flushSize));

        Volatile.Write(ref _flushSize, flushSize);
    }

    /// <exception cref="ArgumentException"><paramref name="flushIntervalInMilliseconds"/> is not from 1000 to 86400000.</exception>
    internal void SetFlushInterval(int flushIntervalInMilliseconds)
    {
        if (flushIntervalInMilliseconds is < MinFlushIntervalMs or > MaxFlushIntervalMs)
        {
            throw new ArgumentException(
                $"Flush interval must be from {MinFlushIntervalMs} to {MaxFlushIntervalMs} milliseconds.",
                nameof(flushIntervalInMilliseconds));
        }

        Volatile.Write(ref _flushIntervalMs, flushIntervalInMilliseconds);
    }

    /// <summary>
    /// Sets <see cref="FlushSize"/> and <see cref="FlushIntervalMs"/> to values read from them earlier, where
    /// <see langword="null"/> leaves a default unset. The values are not checked against the ranges.
    /// </summary>
    internal void Restore(int? flushSize, int? flushIntervalMs)
    {
        Volatile.Write(ref _flushSize, flushSize ?? 0);
        Volatile.Write(ref _flushIntervalMs, flushIntervalMs ?? 0);
    }
}
