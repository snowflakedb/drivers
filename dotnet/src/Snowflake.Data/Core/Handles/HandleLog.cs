using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Core.Handles;

internal static partial class HandleLog
{
    private const int EventIdBase = 1000;

    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Warning, Message = "Failed to release the {HandleKind} handle")]
    public static partial void ReleaseFailed(this ILogger logger, Exception exception, string handleKind);
}
