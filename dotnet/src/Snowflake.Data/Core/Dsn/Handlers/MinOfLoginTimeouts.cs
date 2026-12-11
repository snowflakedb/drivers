using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Reads LOGIN_TIMEOUT as the smallest finite value among LOGIN_TIMEOUT, CONNECTION_TIMEOUT and RETRY_TIMEOUT that the
/// caller set.
/// </summary>
/// <remarks>
/// For backward compatibility, the old driver bounded the login by CONNECTION_TIMEOUT, lowered to RETRY_TIMEOUT when that
/// is smaller. sf_core has one login budget, <c>login_timeout</c>, so the wrapper sends the combined value under that
/// name. CONNECTION_TIMEOUT and RETRY_TIMEOUT are read through their own read handlers, so a value counts after their
/// minimum and cap apply. A parameter the caller left absent or empty does not count, and when none is set the value is
/// the default of LOGIN_TIMEOUT. The result is <see cref="Timeout.InfiniteTimeSpan"/> only when every value that counts
/// is infinite.
/// </remarks>
internal sealed class MinOfLoginTimeouts : IDsnParamReadHandler<TimeSpan>
{
    private MinOfLoginTimeouts()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static MinOfLoginTimeouts Instance { get; } = new();

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read)
    {
        var isSet = IsSet(store, context.ParamName);
        var result = isSet ? read : (TimeSpan?)null;

        if (IsSet(store, DsnParamsRegistry.ConnectionTimeoutName)
            && store.TryReadNamed<TimeSpan>(DsnParamsRegistry.ConnectionTimeoutName, out var connection))
            result = Smaller(result, connection);

        if (IsSet(store, DsnParamsRegistry.RetryTimeoutName)
            && store.TryReadNamed<TimeSpan>(DsnParamsRegistry.RetryTimeoutName, out var retry))
            result = Smaller(result, retry);

        return result ?? read;
    }

    private static bool IsSet(IReadOnlyDsnParamStore store, string name) =>
        store.TryGetValue(name, out var raw) && raw.Length != 0;

    private static TimeSpan Smaller(TimeSpan? current, TimeSpan candidate)
    {
        if (current is null || current == Timeout.InfiniteTimeSpan)
            return candidate;

        return candidate == Timeout.InfiniteTimeSpan || current <= candidate ? current.Value : candidate;
    }
}
