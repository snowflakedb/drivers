using Snowflake.Data.Compatibility;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>Opens a new session for every acquire and closes it on release. No session is kept.</summary>
internal sealed class NoReuseSessionSource : ISessionSource
{
    private readonly bool _counted;
    private readonly PartitionBinding _binding = new();
    private int _liveSessions;

    /// <summary>Creates a source that counts sessions only when <paramref name="config"/> enables pooling.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="config"/> is null.</exception>
    internal NoReuseSessionSource(ConnectionPoolConfig config)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(config, nameof(config));
        _counted = config.PoolingEnabled;
    }

    public int CurrentSize => Volatile.Read(ref _liveSessions);

    public void Clear()
    {
    }

    public void Bind(ISnowflakeDbConnectionPoolPartition owner) => _binding.Bind(owner);

    public void Retire()
    {
    }

    public PooledSession Acquire(ISnowflakeDbConnectionPoolPartition owner, IDatabaseDriverService driver, SessionOptions options)
    {
        var opened = SessionOpener.Open(driver, options);
        return Track(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context);
    }

    public async Task<PooledSession> AcquireAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        var opened = await SessionOpener.OpenAsync(driver, options, cancellationToken).ConfigureAwait(false);
        return Track(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context);
    }

    public void Release(PooledSession session)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (SessionRelease.TryBegin(session))
            SessionRelease.Close(session, Complete);
    }

    public async Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (SessionRelease.TryBegin(session))
            await SessionRelease.CloseAsync(session, Complete, cancellationToken).ConfigureAwait(false);
    }

    public void Discard(PooledSession session)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        SessionRelease.Discard(session, Complete);
    }

    public Task DiscardAsync(PooledSession session, CancellationToken cancellationToken)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        return SessionRelease.DiscardAsync(session, Complete, cancellationToken);
    }

    private void Complete(PooledSession session)
    {
        session.CompleteRelease();
        if (session.Counted)
            Interlocked.Decrement(ref _liveSessions);
    }

    private PooledSession Track(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        SessionContext context)
    {
        var session = new PooledSession(owner, driver, dbHandle, connHandle, context, DateTimeOffset.UtcNow, _counted);
        if (_counted)
            Interlocked.Increment(ref _liveSessions);
        return session;
    }
}
