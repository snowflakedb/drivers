using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Logging;

/// <summary>Log events for opening a connection and resolving its connection string.</summary>
internal static partial class ConnectionLog
{
    private const int EventIdBase = 2000;

    /// <summary>A connection-string parameter the driver does not support was dropped.</summary>
    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Warning,
        Message = "Connection parameter {Parameter} is not supported by this driver and is ignored")]
    internal static partial void UnsupportedParameterIgnored(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter was not sent under its own key because its handlers wrote other keys.</summary>
    [LoggerMessage(EventId = EventIdBase + 6, Level = LogLevel.Debug,
        Message = "Connection parameter {Parameter} is applied through the options derived from it, not sent itself")]
    internal static partial void TransposedParameterNotSent(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter the wrapper reads itself was not sent to sf_core.</summary>
    [LoggerMessage(EventId = EventIdBase + 7, Level = LogLevel.Debug,
        Message = "Connection parameter {Parameter} is read by the driver, not sent to the server")]
    internal static partial void WrapperOnlyParameterNotSent(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter is set to an empty value, so the driver uses its default.</summary>
    [LoggerMessage(EventId = EventIdBase + 8, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is empty. Using the default value.")]
    internal static partial void EmptyParameterUsesDefault(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is set to zero, which the driver reads as no timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 9, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is 0. Timeout will be infinite")]
    internal static partial void ZeroTimeoutIsInfinite(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is set to a negative number, which the driver reads as no timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 10, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is negative. Timeout will be infinite")]
    internal static partial void NegativeTimeoutIsInfinite(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is below its minimum, so the driver uses the minimum.</summary>
    [LoggerMessage(EventId = EventIdBase + 11, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is less than the allowed minimum value of {Minimum}. Using the minimum")]
    internal static partial void TimeoutRaisedToMinimum(this ILogger logger, string parameter, TimeSpan minimum);

    /// <summary>Pooling is off by default for an authentication method that the pool does not handle well.</summary>
    [LoggerMessage(EventId = EventIdBase + 12, Level = LogLevel.Information,
        Message = "Disabling connection pooling for {Authentication} authentication")]
    internal static partial void PoolingDisabledForAuthentication(this ILogger logger, string authentication);

    /// <summary>Pooling is explicitly enabled for an authentication method that the pool does not handle well.</summary>
    [LoggerMessage(EventId = EventIdBase + 13, Level = LogLevel.Warning,
        Message = "Connection pooling is enabled for {Authentication} authentication which is not recommended")]
    internal static partial void PoolingNotRecommendedForAuthentication(this ILogger logger, string authentication);

    /// <summary>A key is set more than once in the connection string, so the driver uses its last value.</summary>
    [LoggerMessage(EventId = EventIdBase + 14, Level = LogLevel.Error,
        Message = "Parameter {Parameter} is set more than once in the connection string. The last value is used.")]
    internal static partial void RepeatedParameterUsesLastValue(this ILogger logger, string parameter);

    /// <summary>The pool's wait for an idle session is zero, so a request never waits.</summary>
    [LoggerMessage(EventId = EventIdBase + 15, Level = LogLevel.Warning,
        Message = "Waiting for idle session timeout is 0. There will be no waiting for idle session.")]
    internal static partial void IdleSessionWaitIsZero(this ILogger logger);

    /// <summary>The connection timeout exceeds the retry timeout, so the driver uses the retry timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 16, Level = LogLevel.Warning,
        Message = "Connection timeout greater than retry timeout. Setting connection time same as retry timeout")]
    internal static partial void ConnectionTimeoutCappedByRetryTimeout(this ILogger logger);

    /// <summary>sf_core reported a warning while it applied the connection options.</summary>
    [LoggerMessage(EventId = EventIdBase + 2, Level = LogLevel.Warning,
        Message = "Connection option {Parameter}: {Warning}")]
    internal static partial void CoreOptionWarning(this ILogger logger, string parameter, string warning);

    /// <summary>Opening the connection failed.</summary>
    [LoggerMessage(EventId = EventIdBase + 3, Level = LogLevel.Error, Message = "Opening the connection failed")]
    internal static partial void OpenFailed(this ILogger logger, Exception exception);
}
