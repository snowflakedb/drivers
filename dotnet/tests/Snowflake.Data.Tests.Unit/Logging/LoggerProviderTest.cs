using Microsoft.Extensions.Logging;
using Snowflake.Data;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Logging;

[Collection("CustomLogger")]
[Trait("Category", "Unit")]
[Trait("Category", "Logging")]
public sealed class LoggerProviderTest : IDisposable
{
    private readonly ILogger _previous;

    public LoggerProviderTest()
    {
        _previous = CustomLoggerHolder.Current;
    }

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeFact]
    public void AcceptedSinkReceivesFlattenedEventAndHostGetsNothing()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogInformation(new EventId(7, "opened"), "opened {Name}", "session");

        Assert.Empty(host.Events);
        var evt = Assert.Single(sink.Events);
        Assert.Equal(2u, evt.Level);
        Assert.Equal("opened session", evt.Message);
        Assert.Equal(typeof(SnowflakeDbCommand).FullName, evt.LoggerName);
    }

    [SnowflakeFact]
    public void RejectedSinkFallsBackWithTheStructuredEvent()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Information };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink { Accept = false };
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new SnowflakeServerException("42000", 1003, "syntax error", null);

        logger.LogError(new EventId(9, "failed"), exception, "failed {Name}", "run");

        Assert.Single(sink.Events);
        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Error, evt.Level);
        Assert.Equal(9, evt.EventId.Id);
        Assert.Equal("failed", evt.EventId.Name);
        Assert.Same(exception, evt.Exception);
        Assert.Equal("failed run", evt.Message);
    }

    [SnowflakeFact]
    public void RoundTripDeliversOriginalLevelEventIdAndAuthoredException()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new SnowflakeServerException("42000", 1003, "syntax error", null);

        logger.LogCritical(new EventId(5, "fatal"), exception, "failed {Name}", "run");

        Assert.Equal([true], sink.Delivered);
        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Critical, evt.Level);
        Assert.Equal(5, evt.EventId.Id);
        Assert.Equal("fatal", evt.EventId.Name);
        Assert.Same(exception, evt.Exception);
        Assert.Equal("failed run", evt.Message);
    }

    [SnowflakeFact]
    public void RoundTripKeepsTraceForTheHostWhileCoreSeesDebug()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogTrace(new EventId(11, "trace"), "trace-event");

        Assert.Equal([(3u, "trace-event")], sink.Events.Select(evt => (evt.Level, evt.Message)).ToArray());
        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Trace, evt.Level);
        Assert.Equal(11, evt.EventId.Id);
    }

    [SnowflakeFact]
    public void RoundTripWrapsAForeignExceptionAndKeepsTheOriginalForDebug()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = Thrown(new InvalidOperationException("boom"));

        logger.LogError(new EventId(9, "failed"), exception, "failed {Name}", "run");

        Assert.Equal([true, true], sink.Delivered);
        Assert.Equal(2, host.Events.Count);
        var error = host.Events[0];
        Assert.Equal(LogLevel.Error, error.Level);
        Assert.Equal(9, error.EventId.Id);
        Assert.Equal("failed run", error.Message);
        var logged = Assert.IsType<LoggedException>(error.Exception);
        Assert.Equal(typeof(InvalidOperationException).FullName, logged.Message);
        Assert.Contains(nameof(Thrown), logged.StackTrace, StringComparison.Ordinal);
        Assert.DoesNotContain("boom", logged.ToString(), StringComparison.Ordinal);
        var debug = host.Events[1];
        Assert.Equal(LogLevel.Debug, debug.Level);
        Assert.Same(exception, debug.Exception);
    }

    [SnowflakeFact]
    public void RoundTripWarningWrapsAnAuthoredExceptionWithoutStack()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogWarning(Thrown(new SnowflakeServerException("42000", 1003, "syntax error", null)), "warn");

        var logged = Assert.IsType<LoggedException>(Assert.Single(host.Events).Exception);
        Assert.Equal($"{typeof(SnowflakeServerException).FullName}: syntax error", logged.Message);
        Assert.Null(logged.StackTrace);
    }

    [SnowflakeTheory]
    [InlineData(LogLevel.Warning)]
    [InlineData(LogLevel.Error)]
    public void RootCauseOfACoreErrorReachesOnlyTheDebugEvent(LogLevel level)
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var carrier = SnowflakeException.FromCore(new ServiceException(new DriverException
        {
            Message = "SQL execution internal error",
            VendorCode = 300002,
            RootCause = "GET https://account.snowflake.com/stage?token=abc123 refused",
        }));

        logger.Log(level, carrier, "failed");

        Assert.Equal(2, host.Events.Count);
        var logged = host.Events[0];
        Assert.Equal(level, logged.Level);
        var hostException = Assert.IsType<LoggedException>(logged.Exception);
        Assert.Contains("SQL execution internal error", hostException.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("abc123", hostException.ToString(), StringComparison.Ordinal);
        Assert.All(sink.Events.Take(1), e => Assert.DoesNotContain("abc123", e.Message, StringComparison.Ordinal));
        var debug = host.Events[1];
        Assert.Equal(LogLevel.Debug, debug.Level);
        Assert.Same(carrier, debug.Exception);
        Assert.Contains("abc123", sink.Events[1].Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void EventChangedOnTheWayBackIsNotDeliveredStructured()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink(message => message + " (changed)");
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogInformation("opened");

        Assert.Equal([false], sink.Delivered);
        Assert.Empty(host.Events);
        Assert.False(WrapperLogCorrelation.HasPending);
    }

    [SnowflakeFact]
    public void WarningExceptionSendsTypeThenDebugDetailWhenDebugEnabled()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new InvalidOperationException("boom");

        logger.LogWarning(exception, "warn {Name}", "run");

        Assert.Empty(host.Events);
        Assert.Equal(2, sink.Events.Count);
        Assert.Equal(1u, sink.Events[0].Level);
        Assert.Equal($"warn run: {typeof(InvalidOperationException).FullName}", sink.Events[0].Message);
        Assert.Equal(3u, sink.Events[1].Level);
        Assert.Contains("warn run", sink.Events[1].Message, StringComparison.Ordinal);
        Assert.Contains("InvalidOperationException", sink.Events[1].Message, StringComparison.Ordinal);
        Assert.Contains("boom", sink.Events[1].Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void WarningExceptionOmitsDebugDetailWhenDebugDisabled()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogWarning(new InvalidOperationException("boom"), "warn {Name}", "run");

        var evt = Assert.Single(sink.Events);
        Assert.Equal(1u, evt.Level);
        Assert.Equal($"warn run: {typeof(InvalidOperationException).FullName}", evt.Message);
    }

    [SnowflakeFact]
    public void ErrorForeignExceptionShowsTypeAndStackAndKeepsMessageForDebug()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogError(Thrown(new InvalidOperationException("boom")), "failed {Name}", "run");

        Assert.Equal(2, sink.Events.Count);
        var error = sink.Events[0];
        Assert.Equal(0u, error.Level);
        Assert.Contains("failed run: System.InvalidOperationException", error.Message, StringComparison.Ordinal);
        Assert.Contains(nameof(Thrown), error.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("boom", error.Message, StringComparison.Ordinal);
        var debug = sink.Events[1];
        Assert.Equal(3u, debug.Level);
        Assert.Contains("boom", debug.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void ErrorAuthoredExceptionShowsMessageAndStackWithoutDebugEvent()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogError(Thrown(new SnowflakeServerException("42000", 1003, "syntax error", null)), "failed {Name}", "run");

        var evt = Assert.Single(sink.Events);
        Assert.Equal(0u, evt.Level);
        Assert.Contains($"failed run: {typeof(SnowflakeServerException).FullName}: syntax error", evt.Message, StringComparison.Ordinal);
        Assert.Contains(nameof(Thrown), evt.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void AuthoredExceptionWithForeignInnerShowsOnlyTheInnerType()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new SnowflakeServerException("42000", 1003, "syntax error", null, new TimeoutException("secret-detail"));

        logger.LogError(exception, "failed");

        var evt = Assert.Single(sink.Events);
        Assert.Contains("syntax error ---> System.TimeoutException", evt.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("secret-detail", evt.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void WarningAuthoredExceptionShowsMessageWithoutStack()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogWarning(Thrown(new SnowflakeServerException("42000", 1003, "syntax error", null)), "warn");

        var evt = Assert.Single(sink.Events);
        Assert.Equal(1u, evt.Level);
        Assert.Equal($"warn: {typeof(SnowflakeServerException).FullName}: syntax error", evt.Message);
    }

    [SnowflakeFact]
    public void AggregateExceptionRendersEachInnerByAuthorship()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new AggregateException(
            new InvalidOperationException("foreign-detail"),
            new SnowflakeServerException("42000", 1003, "authored-detail", null));

        logger.LogError(exception, "failed");

        var evt = Assert.Single(sink.Events);
        Assert.Contains("System.InvalidOperationException", evt.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("foreign-detail", evt.Message, StringComparison.Ordinal);
        Assert.Contains("authored-detail", evt.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public void DisabledLevelDoesNotCallSink()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Information };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogDebug("debug-only");

        Assert.Empty(sink.Events);
        Assert.Empty(host.Events);
    }

    [SnowflakeFact]
    public void TroubleshootingSendsEventsBelowTheHostLevelToCoreOnly()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink { IsTroubleshooting = true };
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        Assert.True(logger.IsEnabled(LogLevel.Debug));
        logger.LogDebug("debug-event");

        Assert.Equal([(3u, "debug-event")], sink.Events.Select(evt => (evt.Level, evt.Message)).ToArray());
        Assert.Equal([true], sink.Delivered);
        Assert.Empty(host.Events);
    }

    [SnowflakeFact]
    public void TroubleshootingSendsTheDebugDetailEventAboveTheHostLevel()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Warning };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new LoopbackSink { IsTroubleshooting = true };
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);
        var exception = new InvalidOperationException("boom");

        logger.LogWarning(exception, "warn");

        Assert.Equal([1u, 3u], sink.Events.Select(evt => evt.Level).ToArray());
        var evt = Assert.Single(host.Events);
        Assert.Equal(LogLevel.Warning, evt.Level);
    }

    [SnowflakeFact]
    public void NoCustomLoggerSendsNothingOutsideTroubleshooting()
    {
        SnowflakeDbLoggerConfig.ResetCustomLogger();
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogError("error-event");

        Assert.False(logger.IsEnabled(LogLevel.Error));
        Assert.Empty(sink.Events);
    }

    [SnowflakeFact]
    public void TraceMapsToThreeAndCriticalMapsToZero()
    {
        var host = new CapturingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(host);
        var sink = new RecordingSink();
        var logger = LoggerProvider.GetLogger<SnowflakeDbCommand>(sink);

        logger.LogTrace("trace-event");
        logger.LogCritical("critical-event");

        Assert.Equal([(3u, "trace-event"), (0u, "critical-event")],
            sink.Events.Select(evt => (evt.Level, evt.Message)).ToArray());
    }

    private static Exception Thrown(Exception exception)
    {
        try
        {
            throw exception;
        }
        catch (Exception thrown)
        {
            return thrown;
        }
    }

    private sealed class RecordingSink : ICoreLogEventSink
    {
        public bool Accept { get; set; } = true;
        public bool IsTroubleshooting { get; set; }
        public List<(uint Level, string Message, string LoggerName)> Events { get; } = [];

        public bool TrySend(uint level, string message, string loggerName)
        {
            Events.Add((level, message, loggerName));
            return Accept;
        }
    }

    private sealed class LoopbackSink : ICoreLogEventSink
    {
        private readonly Func<string, string>? _rewrite;

        public LoopbackSink(Func<string, string>? rewrite = null) => _rewrite = rewrite;

        public bool IsTroubleshooting { get; set; }
        public List<(uint Level, string Message)> Events { get; } = [];
        public List<bool> Delivered { get; } = [];

        public bool TrySend(uint level, string message, string loggerName)
        {
            Events.Add((level, message));
            var returned = _rewrite?.Invoke(message) ?? message;
            Delivered.Add(WrapperLogCorrelation.TryDeliver(CustomLoggerHolder.Current, returned, loggerName));
            return true;
        }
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
