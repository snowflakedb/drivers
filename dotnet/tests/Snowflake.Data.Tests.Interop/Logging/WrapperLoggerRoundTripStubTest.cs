using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Interop;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Tests.Interop.Logging;

[Collection("Interop")]
[Trait("Category", "Interop")]
[Trait("Category", "Logging")]
public sealed class WrapperLoggerRoundTripStubTest : IDisposable
{
    private readonly ILogger _previous;

    public WrapperLoggerRoundTripStubTest()
    {
        _previous = CustomLoggerHolder.Current;
        SfCoreTransport.EnsureInitialized();
    }

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeFact]
    public void WrapperTraceRoundTripsWithLevelAndEventId()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>();

        logger.LogTrace(new EventId(11, "trace"), "trace-event");

        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Trace, evt.Level);
        Assert.Equal("trace-event", evt.Message);
        Assert.Equal(11, evt.EventId.Id);
        Assert.Equal("trace", evt.EventId.Name);
        Assert.Null(evt.Exception);
    }

    [SnowflakeFact]
    public void WrapperCriticalRoundTripsWithAWrappedForeignException()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Information };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>();

        logger.LogCritical(new EventId(5, "fatal"), new InvalidOperationException("boom"), "failed {Name}", "run");

        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Critical, evt.Level);
        Assert.Equal(5, evt.EventId.Id);
        Assert.Equal("failed run", evt.Message);
        var logged = Assert.IsType<LoggedException>(evt.Exception);
        Assert.Equal(typeof(InvalidOperationException).FullName, logged.Message);
        Assert.DoesNotContain("boom", logged.ToString(), StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void WrapperDebugRoundTripsUnprefixed()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>();

        logger.LogDebug("wrapper debug");

        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Debug, evt.Level);
        Assert.Equal("wrapper debug", evt.Message);
    }

    private sealed class CapturingLogger : ILogger
    {
        public LogLevel MinLevel { get; set; }
        public List<(LogLevel Level, EventId EventId, string Message, Exception? Exception)> Events { get; } = [];

        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => logLevel != LogLevel.None && logLevel >= MinLevel;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            Events.Add((logLevel, eventId, formatter(state, exception), exception));
        }
    }
}
