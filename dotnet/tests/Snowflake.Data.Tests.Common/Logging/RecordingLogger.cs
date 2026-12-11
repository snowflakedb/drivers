using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Tests.Logging;

public sealed class RecordingLogger : ILogger
{
    public LogLevel MinLevel { get; set; }
    public List<(LogLevel Level, string Message)> Events { get; } = [];

    public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;

    public bool IsEnabled(LogLevel logLevel) => logLevel != LogLevel.None && logLevel >= MinLevel;

    public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
    {
        Events.Add((logLevel, formatter(state, exception)));
    }
}
