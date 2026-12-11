using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Turns a timeout set to zero into <see cref="Timeout.InfiniteTimeSpan"/>, and logs a warning for a timeout set to
/// zero or a negative number.
/// </summary>
/// <remarks><see cref="DsnParser"/> already reads a negative number as infinite.</remarks>
internal sealed class InfiniteUnlessPositive : IDsnParamReadHandler<TimeSpan>
{
    private InfiniteUnlessPositive()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static InfiniteUnlessPositive Instance { get; } = new();

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read)
    {
        if (read == TimeSpan.Zero)
        {
            context.Logger.ZeroTimeoutIsInfinite(context.ParamName);
            return Timeout.InfiniteTimeSpan;
        }

        if (read == Timeout.InfiniteTimeSpan)
            context.Logger.NegativeTimeoutIsInfinite(context.ParamName);

        return read;
    }
}
