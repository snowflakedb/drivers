using Microsoft.Extensions.Logging;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;

namespace Snowflake.Data.Logging;

internal sealed class SfCoreLogEventSink : ICoreLogEventSink
{
    internal static readonly SfCoreLogEventSink Instance = new();

    private SfCoreLogEventSink()
    {
    }

    public bool IsTroubleshooting => SfCoreTransport.IsTroubleshooting;

    public bool TrySend(uint level, string message, string loggerName)
    {
        if (!SfCoreTransport.IsInitialized)
            return false;

        try
        {
            return SfCoreInteropProvider.SfCore.LogEvent(level, message, loggerName) == 0;
        }
        catch
        {
            return false;
        }
    }
}

internal static class LoggerProvider
{
    internal static ILogger<T> GetLogger<T>() => GetLogger<T>(SfCoreLogEventSink.Instance);

    internal static ILogger<T> GetLogger<T>(ICoreLogEventSink sink) => new Logger<T>(sink);

    private sealed class Logger<T> : ILogger<T>
    {
        private const uint DebugWireLevel = 3;
        private static readonly string LoggerName = typeof(T).FullName ?? typeof(T).Name;

        private readonly ICoreLogEventSink _sink;

        internal Logger(ICoreLogEventSink sink) => _sink = sink;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            try
            {
                // As in the other wrappers, the host logger's level decides which events reach sf_core, so with no
                // custom logger nothing is sent. Troubleshooting mode sends every event, for sf_core's troubleshooting log.
                if (!IsEnabled(logLevel))
                    return;

                var message = formatter(state, exception);
                var hostException = exception is null ? null : ForHost(logLevel, exception);
                Emit(ToWireLevel(logLevel), Flatten(logLevel, message, exception),
                    target => Deliver(target, logLevel, eventId, state, hostException, formatter));

                if (exception is not null
                    && OmitsExceptionDetail(logLevel, exception)
                    && IsEnabled(LogLevel.Debug))
                {
                    Emit(DebugWireLevel, message + Environment.NewLine + exception,
                        target => Deliver(target, LogLevel.Debug, eventId, state, exception, formatter));
                }
            }
            catch
            {
                // Logging must never throw into the driver call that logged: a failing formatter, sf_core call, or
                // host ILogger drops the event, and there is no other channel left to report the failure on.
            }
        }

        public bool IsEnabled(LogLevel logLevel) =>
            logLevel != LogLevel.None && (CustomLoggerHolder.Current.IsEnabled(logLevel) || _sink.IsTroubleshooting);

        public IDisposable? BeginScope<TState>(TState state) where TState : notnull =>
            CustomLoggerHolder.Current.BeginScope(state);

        private void Emit(uint wireLevel, string text, Action<ILogger> deliver)
        {
            if (!WrapperLogCorrelation.Send(_sink, wireLevel, text, LoggerName, deliver))
                deliver(CustomLoggerHolder.Current);
        }

        private static void Deliver<TState>(ILogger target, LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            if (target.IsEnabled(logLevel))
                target.Log(logLevel, eventId, state, exception, formatter);
        }

        private static uint ToWireLevel(LogLevel logLevel) => logLevel switch
        {
            LogLevel.Critical or LogLevel.Error => 0,
            LogLevel.Warning => 1,
            LogLevel.Information => 2,
            _ => DebugWireLevel,
        };

        private static Exception ForHost(LogLevel logLevel, Exception exception) => logLevel switch
        {
            LogLevel.Debug or LogLevel.Trace => exception,
            LogLevel.Error or LogLevel.Critical when !ExceptionLogRenderer.HasForeign(exception) => exception,
            _ => new LoggedException(exception, includeStack: logLevel is LogLevel.Error or LogLevel.Critical),
        };

        private static string Flatten(LogLevel logLevel, string message, Exception? exception)
        {
            if (exception is null)
                return message;

            if (logLevel is LogLevel.Debug or LogLevel.Trace)
                return message + Environment.NewLine + exception;

            return message + ": " + ExceptionLogRenderer.Render(exception, includeStack: logLevel is LogLevel.Error or LogLevel.Critical);
        }

        private static bool OmitsExceptionDetail(LogLevel logLevel, Exception exception) =>
            logLevel is LogLevel.Information or LogLevel.Warning
            || (logLevel is LogLevel.Error or LogLevel.Critical && ExceptionLogRenderer.HasForeign(exception));
    }
}
