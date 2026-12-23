namespace Snowflake.Data.Core.Session;

/// <summary>Pool settings for one partition.</summary>
/// <remarks>
/// <c>ConnectionPoolConfigParser</c> reads the settings from a connection string and holds the configuration of a
/// connection string that sets no pool key.
/// </remarks>
/// <param name="MaxPoolSize">Configured maximum number of sessions.</param>
/// <param name="MinPoolSize">Configured minimum number of sessions.</param>
/// <param name="ChangedSession">How a session is treated after its session context changes.</param>
/// <param name="WaitingForIdleSessionTimeout">How long a request waits for an idle session.</param>
/// <param name="ExpirationTimeout">How long a session may stay in the partition.</param>
/// <param name="PoolingEnabled">Whether the partition pools sessions.</param>
/// <param name="ConnectionTimeout">How long opening a session may take.</param>
internal sealed record ConnectionPoolConfig(
    int MaxPoolSize,
    int MinPoolSize,
    ChangedSessionBehavior ChangedSession,
    TimeSpan WaitingForIdleSessionTimeout,
    TimeSpan ExpirationTimeout,
    bool PoolingEnabled,
    TimeSpan ConnectionTimeout)
{
    private static readonly TimeSpan s_idleRetirementWithoutExpiration = TimeSpan.FromHours(1);

    /// <summary>
    /// How long a partition that holds no session stays registered after its last use: <see cref="ExpirationTimeout"/>,
    /// or one hour, the default expiration timeout, when <see cref="ExpirationTimeout"/> is infinite.
    /// </summary>
    internal TimeSpan IdleRetirementTimeout =>
        ExpirationTimeout >= TimeSpan.Zero ? ExpirationTimeout : s_idleRetirementWithoutExpiration;
}
