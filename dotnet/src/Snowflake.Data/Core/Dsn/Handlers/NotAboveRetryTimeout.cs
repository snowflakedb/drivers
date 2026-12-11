using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Lowers the connection timeout to <see cref="DsnParamsRegistry.RetryTimeout"/> when the retry timeout is finite and smaller,
/// and logs a warning.
/// </summary>
/// <remarks>
/// The retry timeout is read through its own read handlers, so its minimum applies before the comparison. An infinite
/// connection timeout is left unchanged, and a retry timeout that does not parse leaves the connection timeout unchanged.
/// </remarks>
internal sealed class NotAboveRetryTimeout : IDsnParamReadHandler<TimeSpan>
{
    private NotAboveRetryTimeout()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static NotAboveRetryTimeout Instance { get; } = new();

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read)
    {
        if (!store.TryReadNamed<TimeSpan>(DsnParamsRegistry.RetryTimeoutName, out var retryTimeout))
            return read;

        if (retryTimeout == Timeout.InfiniteTimeSpan || retryTimeout >= read)
            return read;

        context.Logger.ConnectionTimeoutCappedByRetryTimeout();
        return retryTimeout;
    }
}
