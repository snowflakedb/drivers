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
    /// Number of counted sessions that are idle or checked out, including sessions that are still opening.
    /// A session opened while pooling is disabled is not included.
    /// </summary>
    int CurrentSize { get; }

    /// <summary>Closes the idle sessions. A session that is checked out is closed on release instead of being kept.</summary>
    void Clear();

    /// <summary>Binds this source to <paramref name="owner"/>, the one partition it serves.</summary>
    /// <remarks>Binding the partition that is already bound does nothing.</remarks>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="owner"/> is null.</exception>
    /// <exception cref="ArgumentException">Thrown when the source is already bound to another partition.</exception>
    void Bind(ISnowflakeDbConnectionPoolPartition owner);

    /// <summary>
    /// Closes the idle sessions and stops the source for good, once its partition can no longer be looked up. Callers
    /// waiting for a session fail as on a wait timeout, a session that is checked out is closed on release, and a later
    /// acquire opens a session that is not counted and is closed on release. Calling it again does nothing more.
    /// </summary>
    void Retire();

    /// <summary>
    /// Takes an idle session or opens one, owned by <paramref name="owner"/>. A failure releases any handle this call
    /// created and leaves the count unchanged. Returns null, and takes nothing, once <see cref="TryRetire"/> has retired
    /// the source; the caller then gets its session from the partition registered for its key.
    /// </summary>
    PooledSession? Acquire(ISnowflakeDbConnectionPoolPartition owner, IDatabaseDriverService driver, SessionOptions options);

    /// <summary>
    /// Takes an idle session or opens one, owned by <paramref name="owner"/>, as <see cref="Acquire"/> does. A token that
    /// is already cancelled throws before anything is taken.
    /// </summary>
    Task<PooledSession?> AcquireAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken);

    /// <summary>
    /// Keeps <paramref name="session"/> idle for reuse, or closes its connection and releases its handles. A counted
    /// session that is closed leaves the live count.
    /// </summary>
    /// <remarks>
    /// <para>
    /// When closing the connection fails, the handles stay allocated, the session stays counted, and the exception
    /// propagates, so a later call retries the close; the retry never keeps the session.
    /// When a <see cref="Discard"/> was requested while the close ran, the session is discarded before the exception
    /// propagates. When the connection closes and releasing a handle fails, the session is released and the first
    /// failure propagates. A call made while another release of the session is running throws a carrier with
    /// <see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/> and leaves that release alone.
    /// </para>
    /// <para>
    /// The caller drops its reference after a release that did not throw. A kept session may be handed to another
    /// caller at once, and a call with the old reference would then release that caller's session.
    /// </para>
    /// </remarks>
    void Release(PooledSession session);

    /// <summary>
    /// Closes <paramref name="session"/> as <see cref="Release"/> does, without blocking. The logout honors
    /// <paramref name="cancellationToken"/>.
    /// </summary>
    /// <remarks>
    /// When closing the connection fails or is cancelled, the handles stay allocated, the session stays counted, and the
    /// exception propagates, so a later call retries. When the connection closes, both handle releases run whatever the
    /// token, and the session leaves the count. A <see cref="Discard"/> requested while the close ran, a call made while
    /// another release is running, and the reference held after a successful release are handled as in
    /// <see cref="Release"/>.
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

    /// <summary>
    /// Removes the idle sessions that outlived the expiration timeout and closes them in the background. Their slots are
    /// free when this returns. A session that is checked out is left alone.
    /// </summary>
    void EvictExpired();

    /// <summary>
    /// Retires the source and returns true when it holds no session, no caller waits for one, and nothing used it for
    /// longer than <see cref="ConnectionPoolConfig.IdleRetirementTimeout"/>. A retired source keeps nothing and its
    /// acquires return null. Returns true again once retired, and false for a source that <see cref="Retire"/> stopped.
    /// </summary>
    bool TryRetire();
}
