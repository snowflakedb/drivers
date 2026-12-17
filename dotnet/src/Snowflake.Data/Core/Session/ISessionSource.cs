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
    /// Closes <paramref name="session"/>. A counted session leaves the live count even when closing fails.
    /// A second call does nothing.
    /// </summary>
    void Release(PooledSession session);

    /// <summary>
    /// Closes <paramref name="session"/> as <see cref="Release"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>; the session's handles are released and the session leaves the count even when it
    /// is cancelled.
    /// </summary>
    Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken);
}
