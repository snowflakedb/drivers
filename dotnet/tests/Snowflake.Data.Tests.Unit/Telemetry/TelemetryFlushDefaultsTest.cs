using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[Trait("Category", "Unit")]
public sealed class TelemetryFlushDefaultsTest
{
    private readonly TelemetryFlushDefaults _defaults = new();

    [SnowflakeFact]
    public void ShouldHaveNoDefaultsWhileNoneIsSet()
    {
        Assert.Null(_defaults.FlushSize);
        Assert.Null(_defaults.FlushIntervalMs);
    }

    [SnowflakeFact]
    public void ShouldKeepEachDefaultThatIsSet()
    {
        _defaults.SetFlushSize(50);

        Assert.Equal(50, _defaults.FlushSize);
        Assert.Null(_defaults.FlushIntervalMs);

        _defaults.SetFlushInterval(30_000);

        Assert.Equal(50, _defaults.FlushSize);
        Assert.Equal(30_000, _defaults.FlushIntervalMs);
    }

    [SnowflakeTheory]
    [InlineData(null, null)]
    [InlineData(50, null)]
    [InlineData(null, 30_000)]
    [InlineData(50, 30_000)]
    public void ShouldRestoreEarlierDefaults(int? flushSize, int? flushIntervalMs)
    {
        _defaults.SetFlushSize(70);
        _defaults.SetFlushInterval(40_000);

        _defaults.Restore(flushSize, flushIntervalMs);

        Assert.Equal(flushSize, _defaults.FlushSize);
        Assert.Equal(flushIntervalMs, _defaults.FlushIntervalMs);
    }

    [SnowflakeFact]
    public void ShouldKeepTheLatestDefault()
    {
        _defaults.SetFlushSize(50);
        _defaults.SetFlushSize(60);

        Assert.Equal(60, _defaults.FlushSize);
    }

    [SnowflakeTheory]
    [InlineData(1)]
    [InlineData(100)]
    [InlineData(10_000)]
    public void ShouldAcceptFlushSizeInsideTheRange(int flushSize)
    {
        _defaults.SetFlushSize(flushSize);

        Assert.Equal(flushSize, _defaults.FlushSize);
    }

    [SnowflakeTheory]
    [InlineData(0)]
    [InlineData(-1)]
    [InlineData(10_001)]
    public void ShouldRejectFlushSizeOutsideTheRangeAndKeepThePreviousOne(int flushSize)
    {
        _defaults.SetFlushSize(50);

        var exception = Assert.Throws<ArgumentException>(() => _defaults.SetFlushSize(flushSize));

        Assert.Equal("flushSize", exception.ParamName);
        Assert.Equal(50, _defaults.FlushSize);
    }

    [SnowflakeTheory]
    [InlineData(1_000)]
    [InlineData(60_000)]
    [InlineData(86_400_000)]
    public void ShouldAcceptFlushIntervalInsideTheRange(int interval)
    {
        _defaults.SetFlushInterval(interval);

        Assert.Equal(interval, _defaults.FlushIntervalMs);
    }

    [SnowflakeTheory]
    [InlineData(0)]
    [InlineData(999)]
    [InlineData(-1)]
    [InlineData(86_400_001)]
    public void ShouldRejectFlushIntervalOutsideTheRangeAndKeepThePreviousOne(int interval)
    {
        _defaults.SetFlushInterval(30_000);

        var exception = Assert.Throws<ArgumentException>(() => _defaults.SetFlushInterval(interval));

        Assert.Equal("flushIntervalInMilliseconds", exception.ParamName);
        Assert.Equal(30_000, _defaults.FlushIntervalMs);
    }
}
