using Microsoft.Extensions.Logging;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Logging;

/// <summary>
/// Carries the structured form of one wrapper log event around <c>sf_core_log_event</c>, which only carries text.
/// </summary>
/// <remarks>
/// sf_core hands a wrapper event back to the log callback on the thread that sent it, before
/// <c>sf_core_log_event</c> returns, so the pending event lives in a thread-static slot for the duration of
/// <see cref="Send"/>. The callback delivers it only when the logger name and text it receives match what was sent;
/// any other event, including one sf_core changed, is delivered as text.
/// </remarks>
internal static class WrapperLogCorrelation
{
    [ThreadStatic]
    private static PendingEvent? t_pending;

    internal static bool HasPending => t_pending is not null;

    internal static bool Send(ICoreLogEventSink sink, uint level, string text, string loggerName, Action<ILogger> deliver)
    {
        t_pending = new PendingEvent(text, loggerName, deliver);
        try
        {
            return sink.TrySend(level, text, loggerName);
        }
        finally
        {
            t_pending = null;
        }
    }

    internal static bool TryDeliver(ILogger host, string text, string loggerName)
    {
        var pending = t_pending;
        if (pending is null
            || !string.Equals(pending.LoggerName, loggerName, StringComparison.Ordinal)
            || !string.Equals(pending.Text, text, StringComparison.Ordinal))
        {
            return false;
        }

        t_pending = null;
        pending.Deliver(host);
        return true;
    }

    private sealed record PendingEvent(string Text, string LoggerName, Action<ILogger> Deliver);
}
