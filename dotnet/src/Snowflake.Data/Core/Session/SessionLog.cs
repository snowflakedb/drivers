using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Core.Session;

/// <summary>Log events for opening and releasing a session.</summary>
internal static partial class SessionLog
{
    private const int EventIdBase = 5000;

    /// <summary>A release RPC failed and the caller continues with the remaining handles.</summary>
    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Warning, Message = "Releasing a session handle failed.")]
    internal static partial void SessionHandleReleaseFailed(this ILogger logger, Exception exception);

    /// <summary>Closing the connection of a discarded session failed, so its Snowflake session may stay open until it expires.</summary>
    [LoggerMessage(EventId = EventIdBase + 2, Level = LogLevel.Warning, Message = "Closing a discarded session failed; its handles are released anyway.")]
    internal static partial void SessionCloseFailed(this ILogger logger, Exception exception);

    /// <summary>Reading the session context failed on release, so the session is closed instead of kept.</summary>
    [LoggerMessage(EventId = EventIdBase + 3, Level = LogLevel.Warning, Message = "Reading the session context failed; the session is closed instead of returned to the pool.")]
    internal static partial void SessionContextUnreadable(this ILogger logger, Exception exception);

    /// <summary>
    /// Opening a session in the background to reach the minimum pool size failed. The failure is handled, so the event
    /// carries the exception type and message without a stack trace.
    /// </summary>
    [LoggerMessage(EventId = EventIdBase + 4, Level = LogLevel.Warning, Message = "Opening a session in the background to reach the minimum pool size failed: {ExceptionType}: {ExceptionMessage}")]
    internal static partial void SessionWarmUpFailed(this ILogger logger, string exceptionType, string exceptionMessage);
}
