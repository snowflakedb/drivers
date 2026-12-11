using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Core.Session;

/// <summary>Log events for opening and releasing a session.</summary>
internal static partial class SessionLog
{
    private const int EventIdBase = 5000;

    /// <summary>A release RPC failed and the caller continues with the remaining handles.</summary>
    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Warning, Message = "Releasing a session handle failed.")]
    internal static partial void SessionHandleReleaseFailed(this ILogger logger, Exception exception);
}
