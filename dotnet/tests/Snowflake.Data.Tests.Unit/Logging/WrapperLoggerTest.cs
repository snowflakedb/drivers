using Microsoft.Extensions.Logging;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Tests.Logging;

[Collection("CustomLogger")]
[Trait("Category", "Unit")]
[Trait("Category", "Logging")]
public sealed class WrapperLoggerTest : IDisposable
{
    private readonly ILogger _previous;

    public WrapperLoggerTest()
    {
        _previous = CustomLoggerHolder.Current;
    }

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeFact]
    public void DeliversWrapperDebugEventsToCustomLoggerAndDisablesAfterReset()
    {
        var logger = new RecordingLogger { MinLevel = LogLevel.Debug };
        SnowflakeDbLoggerConfig.SetCustomLogger(logger);

        _ = new SnowflakeDbCommand();

        Assert.Contains(
            logger.Events,
            evt => evt.Level == LogLevel.Debug
                   && evt.Message.Contains("Constructing SnowflakeDbCommand class", StringComparison.Ordinal));

        SnowflakeDbLoggerConfig.ResetCustomLogger();

        Assert.False(LoggerProvider.GetLogger<SnowflakeDbCommand>().IsEnabled(LogLevel.Debug));
    }
}
