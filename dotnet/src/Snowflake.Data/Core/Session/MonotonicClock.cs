using System.Diagnostics;

namespace Snowflake.Data.Core.Session;

/// <summary>Reads time that moves forward at a steady rate and never jumps when the system clock is changed.</summary>
internal static class MonotonicClock
{
    private static readonly double s_ticksPerTimestamp = (double)TimeSpan.TicksPerSecond / Stopwatch.Frequency;

    /// <summary>
    /// Returns the time elapsed since a fixed point chosen by the operating system. Only the difference between two
    /// readings is meaningful.
    /// </summary>
    internal static TimeSpan Now() => TimeSpan.FromTicks((long)(Stopwatch.GetTimestamp() * s_ticksPerTimestamp));
}
