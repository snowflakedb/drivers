using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>One connection-pool partition.</summary>
internal interface ISnowflakeDbConnectionPoolPartition
{
    /// <summary>Configured maximum number of sessions.</summary>
    int MaxPoolSize { get; }

    /// <summary>Configured minimum number of sessions.</summary>
    int MinPoolSize { get; }

    /// <summary>
    /// Number of pooled sessions checked out and not yet released.
    /// A session opened while pooling is disabled is not included.
    /// </summary>
    int CurrentPoolSize { get; }

    /// <summary>Whether the partition pools sessions.</summary>
    bool PoolingEnabled { get; }

    /// <summary>How long a session may stay in the partition.</summary>
    TimeSpan ExpirationTimeout { get; }

    /// <summary>How long opening a session may take.</summary>
    TimeSpan ConnectionTimeout { get; }

    /// <summary>How long a request waits for an idle session.</summary>
    TimeSpan WaitingForIdleSessionTimeout { get; }

    /// <summary>How a session is treated after its session context changes.</summary>
    ChangedSessionBehavior ChangedSession { get; }

    /// <summary>Does not close a session that is checked out.</summary>
    void Clear();

    /// <summary>Opens a new session. A failure releases any handle this call created and leaves the count unchanged.</summary>
    PooledSession Acquire(IDatabaseDriverService driver, SessionOptions options);

    /// <summary>Opens a new session. A failure releases any handle this call created and leaves the count unchanged.</summary>
    Task<PooledSession> AcquireAsync(IDatabaseDriverService driver, SessionOptions options, CancellationToken cancellationToken);

    /// <summary>
    /// Closes <paramref name="session"/>. A counted session leaves the live count.
    /// A second call does nothing.
    /// </summary>
    /// <exception cref="InvalidOperationException">Thrown when <paramref name="session"/> belongs to another partition.</exception>
    void Release(PooledSession session);

    /// <summary>
    /// Closes <paramref name="session"/> as <see cref="Release"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>; the session's handles are released and the session leaves the count even when it
    /// is cancelled.
    /// </summary>
    /// <exception cref="InvalidOperationException">Thrown when <paramref name="session"/> belongs to another partition.</exception>
    Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken);
}
