using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Rounds a positive timeout up to whole seconds, leaves <see cref="Timeout.InfiniteTimeSpan"/> unchanged, and reads
/// zero as minus one second.
/// </summary>
/// <remarks>
/// sf_core reads CLEANUP_WAIT as no bound when it is <c>0</c> and as no wait when it is negative today, the reverse of
/// the old driver's zero. <see cref="DsnParser.FormatForCore{T}"/> formats an infinite timeout as <c>0</c> and minus one
/// second as <c>-1</c>. The handler goes last in a parameter's read handlers, because the value it returns is the one
/// sent to sf_core.
/// </remarks>
internal sealed class WholeSecondsKeepingInfinite : IDsnParamReadHandler<TimeSpan>
{
    private WholeSecondsKeepingInfinite()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static WholeSecondsKeepingInfinite Instance { get; } = new();

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read) =>
        read == Timeout.InfiniteTimeSpan ? read
        : read == TimeSpan.Zero ? TimeSpan.FromSeconds(-1)
        : TimeSpan.FromSeconds(Math.Ceiling(read.TotalSeconds));
}
