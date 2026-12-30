using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[Collection(TelemetryFlushDefaultsCollection.Name)]
[Trait("Category", "Unit")]
public sealed class SessionTelemetryModuleFacadeTest : IDisposable
{
    private const int FlushSize = 42;
    private const int FlushIntervalMs = 12_345;

    private readonly int? _originalFlushSize = TelemetryFlushDefaults.Shared.FlushSize;
    private readonly int? _originalFlushIntervalMs = TelemetryFlushDefaults.Shared.FlushIntervalMs;

    public void Dispose() => TelemetryFlushDefaults.Shared.Restore(_originalFlushSize, _originalFlushIntervalMs);

    [SnowflakeFact]
    public void ShouldSetTheProcessWideDefaultsUsedByNewConnections()
    {
        SessionTelemetryModuleFacade.SetFlushSize(FlushSize);
        SessionTelemetryModuleFacade.SetFlushInterval(FlushIntervalMs);

        Assert.Equal(FlushSize, TelemetryFlushDefaults.Shared.FlushSize);
        Assert.Equal(FlushIntervalMs, TelemetryFlushDefaults.Shared.FlushIntervalMs);
    }

    [SnowflakeFact]
    public void ShouldSendTheProcessWideDefaultsAsCoreOptions()
    {
        SessionTelemetryModuleFacade.SetFlushSize(FlushSize);
        SessionTelemetryModuleFacade.SetFlushInterval(FlushIntervalMs);
        var handler = new DsnHandler(NullLogger.Instance);
        var store = new DsnParamStore(NullLogger.Instance);
        handler.Load("account=a", store);

        var options = handler.ToCoreOptions(store);

        Assert.Equal("42", options["telemetry_flush_size"].StringValue);
        Assert.Equal("12345", options["telemetry_flush_interval_ms"].StringValue);
    }

    [SnowflakeTheory]
    [InlineData(0)]
    [InlineData(10_001)]
    public void ShouldRejectFlushSizeOutsideTheRangeAndKeepTheDefault(int flushSize)
    {
        SessionTelemetryModuleFacade.SetFlushSize(FlushSize);

        var exception = Assert.Throws<ArgumentException>(() => SessionTelemetryModuleFacade.SetFlushSize(flushSize));

        Assert.Equal("flushSize", exception.ParamName);
        Assert.Equal(FlushSize, TelemetryFlushDefaults.Shared.FlushSize);
    }

    [SnowflakeTheory]
    [InlineData(999)]
    [InlineData(86_400_001)]
    public void ShouldRejectFlushIntervalOutsideTheRangeAndKeepTheDefault(int interval)
    {
        SessionTelemetryModuleFacade.SetFlushInterval(FlushIntervalMs);

        var exception = Assert.Throws<ArgumentException>(() => SessionTelemetryModuleFacade.SetFlushInterval(interval));

        Assert.Equal("flushIntervalInMilliseconds", exception.ParamName);
        Assert.Equal(FlushIntervalMs, TelemetryFlushDefaults.Shared.FlushIntervalMs);
    }
}
