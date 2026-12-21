using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>Where one partition gets its sessions from and where it hands them back.</summary>
/// <remarks>
/// A source serves exactly one partition. That partition binds itself with <see cref="Bind"/> when it is created and
/// passes itself as the owner on every call.
/// </remarks>
internal interface ISessionSource
{
    /// <summary>
    /// Number of counted sessions that are checked out and not yet released.
    /// A session opened while pooling is disabled is not included.
    /// </summary>
    int CurrentSize { get; }

    /// <summary>Does not close a session that is checked out.</summary>
    void Clear();

    /// <summary>Binds this source to <paramref name="owner"/>, the one partition it serves.</summary>
    /// <remarks>Binding the partition that is already bound does nothing.</remarks>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="owner"/> is null.</exception>
    /// <exception cref="ArgumentException">Thrown when the source is already bound to another partition.</exception>
    void Bind(ISnowflakeDbConnectionPoolPartition owner);

    /// <summary>Opens a session owned by <paramref name="owner"/>. A failure releases any handle this call created and leaves the count unchanged.</summary>
    PooledSession Acquire(ISnowflakeDbConnectionPoolPartition owner, IDatabaseDriverService driver, SessionOptions options);

    /// <summary>Opens a session owned by <paramref name="owner"/>. A failure releases any handle this call created and leaves the count unchanged.</summary>
    Task<PooledSession> AcquireAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken);

    /// <summary>
    /// Closes the connection of <paramref name="session"/> and releases its handles. A counted session leaves the live count.
    /// A second call after a successful release does nothing.
    /// </summary>
    /// <remarks>
    /// When closing the connection fails, the handles stay allocated, the session stays counted, and the exception propagates, so a later call retries.
    /// When a <see cref="Discard"/> was requested while the close ran, the session is discarded before the exception propagates.
    /// When the connection closes and releasing a handle fails, the session is released and the first failure propagates.
    /// A call made while another release of the session is running throws a carrier with
    /// <see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/> and leaves that release alone.
    /// </remarks>
    void Release(PooledSession session);

    /// <summary>
    /// Closes <paramref name="session"/> as <see cref="Release"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>.
    /// </summary>
    /// <remarks>
    /// When closing the connection fails or is cancelled, the handles stay allocated, the session stays counted, and the exception propagates, so a later call retries.
    /// When the connection closes, both handle releases run whatever the token, and the session leaves the count. A
    /// <see cref="Discard"/> requested while the close ran and a call made while another release is running are handled
    /// as in <see cref="Release"/>.
    /// </remarks>
    Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken);

    /// <summary>
    /// Releases <paramref name="session"/> for good, including after a failed <see cref="Release"/>. Failures are logged and do not propagate.
    /// A counted session leaves the live count. A session that is already released is left alone.
    /// </summary>
    /// <remarks>
    /// While another release of the session is running, this returns at once; that release discards the session if
    /// closing its connection fails.
    /// </remarks>
    void Discard(PooledSession session);

    /// <summary>
    /// Discards <paramref name="session"/> as <see cref="Discard"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>; a logout that fails or is cancelled is logged, and the handle releases run
    /// whatever the token, so the session is always freed.
    /// </summary>
    Task DiscardAsync(PooledSession session, CancellationToken cancellationToken);
}
