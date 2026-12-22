using Snowflake.Data.Core.Errors;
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
    /// Number of pooled sessions in the partition, idle or checked out, including sessions that are still opening.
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

    /// <summary>
    /// Closes the idle sessions. A session that is checked out is closed when its connection closes instead of becoming
    /// idle.
    /// </summary>
    void Clear();

    /// <summary>
    /// Takes an idle session or opens one. A failure releases any handle this call created and leaves the count
    /// unchanged.
    /// </summary>
    PooledSession Acquire(IDatabaseDriverService driver, SessionOptions options);

    /// <summary>
    /// Takes an idle session or opens one. A failure releases any handle this call created and leaves the count
    /// unchanged.
    /// </summary>
    Task<PooledSession> AcquireAsync(IDatabaseDriverService driver, SessionOptions options, CancellationToken cancellationToken);

    /// <summary>
    /// Returns <paramref name="session"/> to the idle list, or closes it and drops it from the live count when it cannot be
    /// reused. A failure to close the connection propagates and leaves the session allocated and counted, so a later call
    /// retries; the retry closes the session and never keeps it. After a release that did not throw, the caller drops its
    /// reference: a kept session may already be checked out by another connection.
    /// </summary>
    /// <exception cref="InvalidOperationException">Thrown when <paramref name="session"/> belongs to another partition.</exception>
    /// <exception cref="SnowflakeException">
    /// The close failed, or another release of the session is running (<see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/>).
    /// </exception>
    void Release(PooledSession session);

    /// <summary>
    /// Closes <paramref name="session"/> as <see cref="Release"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>; when it fails or is cancelled, the session stays allocated and counted, so a
    /// later call retries.
    /// </summary>
    /// <exception cref="InvalidOperationException">Thrown when <paramref name="session"/> belongs to another partition.</exception>
    Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken);

    /// <summary>
    /// Releases <paramref name="session"/> for good, including after a failed <see cref="Release"/>. Failures are logged
    /// and do not propagate. While another release of the session is running, that release discards the session if its
    /// close fails.
    /// </summary>
    void Discard(PooledSession session);

    /// <summary>
    /// Discards <paramref name="session"/> as <see cref="Discard"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>; a logout that fails or is cancelled is logged, and the handle releases run
    /// whatever the token, so the session is always freed.
    /// </summary>
    Task DiscardAsync(PooledSession session, CancellationToken cancellationToken);
}
