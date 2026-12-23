namespace Snowflake.Data.Tests.Session;

/// <summary>A monotonic clock for session sources that moves only when a test advances it.</summary>
internal sealed class FakeClock
{
    private long _ticks = TimeSpan.FromDays(1).Ticks;

    /// <summary>The current reading, passed to a source as its clock.</summary>
    internal TimeSpan Now() => TimeSpan.FromTicks(Interlocked.Read(ref _ticks));

    /// <summary>Moves the clock forward by <paramref name="by"/>.</summary>
    internal void Advance(TimeSpan by) => Interlocked.Add(ref _ticks, by.Ticks);
}
