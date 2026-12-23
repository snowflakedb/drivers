using Snowflake.Data.Compatibility;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>Opens a new session for every acquire and closes it on release. No session is kept.</summary>
/// <remarks>
/// The source tracks every session it opened that is not released yet, counted or not, and when it was last used, so
/// that <see cref="TryRetire"/> retires it only when no session is out.
/// </remarks>
internal sealed class NoReuseSessionSource : ISessionSource
{
    private readonly bool _counted;
    private readonly PartitionBinding _binding = new();
    private readonly TimeSpan _idleRetirementTimeout;
    private readonly Func<TimeSpan> _now;
    private readonly LockObject _gate = new();
    private int _outstanding;
    private TimeSpan _lastUsed;
    private bool _reaped;

    /// <summary>Creates a source that counts sessions only when <paramref name="config"/> enables pooling.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="config"/> is null.</exception>
    internal NoReuseSessionSource(ConnectionPoolConfig config)
        : this(config, MonotonicClock.Now)
    {
    }

    /// <summary>
    /// Creates a source that reads the time from <paramref name="now"/>, which never moves backward, as
    /// <see cref="MonotonicClock.Now"/> does.
    /// </summary>
    /// <exception cref="ArgumentNullException">
    /// Thrown when <paramref name="config"/> or <paramref name="now"/> is null.
    /// </exception>
    internal NoReuseSessionSource(ConnectionPoolConfig config, Func<TimeSpan> now)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(config, nameof(config));
        ArgumentNullExceptionHelper.ThrowIfNull(now, nameof(now));
        _counted = config.PoolingEnabled;
        _idleRetirementTimeout = config.IdleRetirementTimeout;
        _now = now;
        _lastUsed = now();
    }

    public int CurrentSize => _counted ? Volatile.Read(ref _outstanding) : 0;

    public void Clear()
    {
    }

    public void Bind(ISnowflakeDbConnectionPoolPartition owner) => _binding.Bind(owner);

    public void Retire()
    {
    }

    public void EvictExpired()
    {
    }

    public bool TryRetire()
    {
        lock (_gate)
        {
            if (_reaped)
                return true;

            if (_outstanding != 0 || _now() - _lastUsed < _idleRetirementTimeout)
                return false;

            _reaped = true;
            return true;
        }
    }

    public PooledSession? Acquire(ISnowflakeDbConnectionPoolPartition owner, IDatabaseDriverService driver, SessionOptions options)
    {
        if (!TryReserve())
            return null;

        try
        {
            var opened = SessionOpener.Open(driver, options);
            return Create(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context);
        }
        catch
        {
            Unreserve();
            throw;
        }
    }

    public async Task<PooledSession?> AcquireAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (!TryReserve())
            return null;

        try
        {
            var opened = await SessionOpener.OpenAsync(driver, options, cancellationToken).ConfigureAwait(false);
            return Create(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context);
        }
        catch
        {
            Unreserve();
            throw;
        }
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

    private bool TryReserve()
    {
        lock (_gate)
        {
            _lastUsed = _now();
            if (_reaped)
                return false;

            _outstanding++;
            return true;
        }
    }

    private void Unreserve()
    {
        lock (_gate)
        {
            _lastUsed = _now();
            _outstanding--;
        }
    }

    private void Complete(PooledSession session)
    {
        session.CompleteRelease();
        Unreserve();
    }

    private PooledSession Create(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        SessionContext context) =>
        new(owner, driver, dbHandle, connHandle, context, _now(), _counted);
}
