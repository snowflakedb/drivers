using Microsoft.Extensions.Logging;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>
/// Keeps released sessions in an idle list and hands them out again, up to
/// <see cref="ConnectionPoolConfig.MaxPoolSize"/> sessions.
/// </summary>
/// <remarks>
/// <para>
/// Every counter and list is guarded by one lock, and nothing under that lock calls the driver. Sessions are opened,
/// closed, and discarded after the lock is released. A session older than
/// <see cref="ConnectionPoolConfig.ExpirationTimeout"/> is closed on release instead of being kept. A session's age
/// counts from the moment it was opened, on a monotonic clock. A session whose database, schema, warehouse, or role
/// changed since login, as <see cref="SessionContext.HasChangedFrom"/> decides, is closed on release when
/// <see cref="ConnectionPoolConfig.ChangedSession"/> is <see cref="ChangedSessionBehavior.Destroy"/>, and kept with
/// its changed context when it is <see cref="ChangedSessionBehavior.OriginalPool"/>. The idle list hands out the
/// session that was released first, as the old driver does.
/// </para>
/// <para>
/// An idle session marked <see cref="PooledSession.PreventPooling"/> after its release, or one that has expired, is
/// removed when a caller meets it, and <see cref="EvictExpired"/> removes the expired ones too. A removed session
/// frees its slot at once, which wakes a waiter, and is closed in the background, so no caller waits for that close.
/// </para>
/// <para>
/// A caller that finds the partition at its maximum waits for
/// <see cref="ConnectionPoolConfig.WaitingForIdleSessionTimeout"/>, capped at <see cref="int.MaxValue"/> milliseconds.
/// Every path that frees a slot, including a failed open and a discard, wakes one waiter, and a woken waiter either
/// receives a released session or a permit to open one. A waiter that gives up leaves the queue at once and hands back
/// any grant that reached it meanwhile.
/// </para>
/// <para>
/// A retired source keeps nothing. After <see cref="Retire"/>, which closes the idle sessions and fails the waiters, a
/// released session is closed and an acquire opens a session that is not counted. <see cref="TryRetire"/> retires a
/// source that holds no session and has not been used for longer than
/// <see cref="ConnectionPoolConfig.IdleRetirementTimeout"/>; its acquires return null and open nothing.
/// </para>
/// <para>
/// After every acquire that returns a session of the current generation, the source opens sessions in the background
/// until it holds <see cref="ConnectionPoolConfig.MinPoolSize"/>, capped at
/// <see cref="ConnectionPoolConfig.MaxPoolSize"/>; idle, checked-out, and opening sessions all count. It opens none
/// for options whose login identity sf_core reads from a file, for options whose login can need the user, and when
/// <see cref="ConnectionPoolConfig.ExpirationTimeout"/> is zero. A release, <see cref="Clear"/>,
/// <see cref="EvictExpired"/>, and a retired source never start that work. A background open still running when
/// <see cref="Clear"/> or <see cref="Retire"/> runs is not cancelled: its session is closed when it finishes, which
/// logs it out.
/// </para>
/// </remarks>
internal sealed class ReusingSessionSource : ISessionSource
{
    private const string WaitTimedOutMessage = "Could not obtain a connection from the pool within a given timeout";
    private const string UnableToConnectMessage = "Unable to connect";

    private static readonly TimeSpan s_longestWait = TimeSpan.FromMilliseconds(int.MaxValue);
    private static readonly ILogger s_logger = LoggerProvider.GetLogger<ReusingSessionSource>();

    private readonly ConnectionPoolConfig _config;
    private readonly Func<TimeSpan> _now;
    private readonly TimeSpan _waitTimeout;
    private readonly LockObject _gate = new();
    private readonly PartitionBinding _binding = new();
    private readonly Queue<PooledSession> _idle = new();
    private readonly LinkedList<Waiter> _waiters = new();
    private int _total;
    private int _generation;
    private bool _retired;
    private bool _reaped;
    private TimeSpan _lastUsed;

    /// <summary>
    /// Creates a source that enforces the sizes, the wait timeout, and the expiration timeout of
    /// <paramref name="config"/>.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="config"/> is null.</exception>
    internal ReusingSessionSource(ConnectionPoolConfig config)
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
    internal ReusingSessionSource(ConnectionPoolConfig config, Func<TimeSpan> now)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(config, nameof(config));
        ArgumentNullExceptionHelper.ThrowIfNull(now, nameof(now));
        _config = config;
        _now = now;
        _lastUsed = now();
        _waitTimeout = config.WaitingForIdleSessionTimeout > s_longestWait
            ? s_longestWait
            : config.WaitingForIdleSessionTimeout;
    }

    public int CurrentSize => Volatile.Read(ref _total);

    /// <summary>Number of callers that are waiting for a session.</summary>
    internal int WaitingCount
    {
        get
        {
            lock (_gate)
                return _waiters.Count;
        }
    }

    /// <summary>True once <see cref="Retire"/> has run or <see cref="TryRetire"/> has retired the source.</summary>
    internal bool IsRetired
    {
        get
        {
            lock (_gate)
                return _retired;
        }
    }

    internal int IdleCount
    {
        get
        {
            lock (_gate)
                return _idle.Count;
        }
    }

    private bool HasExpirationTimeout => _config.ExpirationTimeout >= TimeSpan.Zero;

    public void Clear()
    {
        List<PooledSession> drained;
        lock (_gate)
        {
            _generation++;
            drained = DrainIdle();
        }

        DiscardAll(drained);
    }

    public void Bind(ISnowflakeDbConnectionPoolPartition owner) => _binding.Bind(owner);

    public void Retire()
    {
        List<PooledSession> drained;
        lock (_gate)
        {
            if (_retired)
                return;

            _retired = true;
            drained = DrainIdle();
            while (DequeueWaiter() is { } waiter)
                waiter.Completion.TrySetResult(Grant.Rejected);
        }

        DiscardAll(drained);
    }

    public void EvictExpired()
    {
        List<PooledSession>? expired = null;
        lock (_gate)
        {
            var now = _now();
            var count = _idle.Count;
            for (var i = 0; i < count; i++)
            {
                var session = _idle.Dequeue();
                if (IsExpired(session, now) && session.TryCheckOut())
                    Remove(session, ref expired);
                else
                    _idle.Enqueue(session);
            }
        }

        CloseInBackground(expired);
    }

    public bool TryRetire()
    {
        lock (_gate)
        {
            if (_retired)
                return _reaped;

            if (_total != 0
                || _waiters.Count != 0
                || _now() - _lastUsed < _config.IdleRetirementTimeout)
                return false;

            _retired = true;
            _reaped = true;
            return true;
        }
    }

    public PooledSession? Acquire(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options)
    {
        if (Reserve() is not { } reservation)
            return null;

        CloseInBackground(reservation.Unusable);
        if (reservation.Waiter is { } waiter)
            reservation = Resolve(waiter, WaitForGrant(waiter), UnableToConnectMessage + ". " + WaitTimedOutMessage);

        var session = reservation.Session ?? Open(owner, driver, options, reservation);
        WarmUp(owner, driver, options, reservation.Generation);
        return session;
    }

    public async Task<PooledSession?> AcquireAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (Reserve() is not { } reservation)
            return null;

        CloseInBackground(reservation.Unusable);
        if (reservation.Waiter is { } waiter)
        {
            var granted = await WaitForGrantAsync(waiter, cancellationToken).ConfigureAwait(false);
            reservation = Resolve(waiter, granted, UnableToConnectMessage);
        }

        var session = reservation.Session
            ?? await OpenAsync(owner, driver, options, reservation, cancellationToken).ConfigureAwait(false);
        WarmUp(owner, driver, options, reservation.Generation);
        return session;
    }

    public void Release(PooledSession session)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (!SessionRelease.TryBegin(session))
            return;

        if (MayKeep(session) && !HasDisallowedChange(session) && TryKeep(session))
            return;

        SessionRelease.Close(session, Complete);
    }

    public async Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (!SessionRelease.TryBegin(session))
            return;

        if (MayKeep(session)
            && !await HasDisallowedChangeAsync(session, cancellationToken).ConfigureAwait(false)
            && TryKeep(session))
            return;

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

    private static bool HasChangedContext(PooledSession session)
    {
        try
        {
            return SessionOpener.ReadContext(session.Driver, session.ConnHandle).HasChangedFrom(session.InitialContext);
        }
        catch (Exception exception)
        {
            s_logger.SessionContextUnreadable(SnowflakeException.FromCoreOrOriginal(exception));
            return true;
        }
    }

    private static async Task<bool> HasChangedContextAsync(PooledSession session, CancellationToken cancellationToken)
    {
        try
        {
            var context = await SessionOpener.ReadContextAsync(session.Driver, session.ConnHandle, cancellationToken)
                .ConfigureAwait(false);
            return context.HasChangedFrom(session.InitialContext);
        }
        catch (Exception exception)
        {
            s_logger.SessionContextUnreadable(SnowflakeException.FromCoreOrOriginal(exception));
            return true;
        }
    }

    private static SnowflakeDriverException WaitTimedOut(string message) =>
        new(SFError.INTERNAL_ERROR, null, new TimeoutException(WaitTimedOutMessage), message);

    private bool HasDisallowedChange(PooledSession session) =>
        _config.ChangedSession == ChangedSessionBehavior.Destroy && HasChangedContext(session);

    private async Task<bool> HasDisallowedChangeAsync(PooledSession session, CancellationToken cancellationToken) =>
        _config.ChangedSession == ChangedSessionBehavior.Destroy
        && await HasChangedContextAsync(session, cancellationToken).ConfigureAwait(false);

    private Reservation? Reserve()
    {
        List<PooledSession>? unusable = null;
        lock (_gate)
        {
            var now = _now();
            _lastUsed = now;
            if (_reaped)
                return null;

            if (_retired)
                return new Reservation(null, null, _generation, Counted: false, unusable);

            while (_idle.Count > 0)
            {
                var session = _idle.Dequeue();
                if (!session.TryCheckOut())
                    continue;

                if (session.PreventPooling || IsExpired(session, now))
                {
                    Remove(session, ref unusable);
                    continue;
                }

                return new Reservation(session, null, _generation, Counted: true, unusable);
            }

            if (_total < _config.MaxPoolSize)
            {
                _total++;
                return new Reservation(null, null, _generation, Counted: true, unusable);
            }

            var waiter = new Waiter();
            waiter.Node = _waiters.AddLast(waiter);
            return new Reservation(null, waiter, _generation, Counted: true, unusable);
        }
    }

    private static void CloseInBackground(IReadOnlyList<PooledSession>? sessions)
    {
        if (sessions is null)
            return;

        foreach (var session in sessions)
            _ = Task.Run(() => SessionRelease.DiscardAsync(session, static closed => closed.CompleteRelease(), SessionOpener.CleanupToken));
    }

    private bool MayKeep(PooledSession session) => !session.PreventPooling && !IsExpired(session, _now());

    private bool IsExpired(PooledSession session, TimeSpan now) =>
        HasExpirationTimeout && now - session.OpenedAt >= _config.ExpirationTimeout;

    private void Remove(PooledSession session, ref List<PooledSession>? removed)
    {
        (removed ??= new List<PooledSession>()).Add(session);
        ReleaseSlot();
    }

    private PooledSession Open(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        Reservation reservation)
    {
        try
        {
            var opened = SessionOpener.Open(driver, options);
            return Create(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context, reservation);
        }
        catch
        {
            FreeSlot(reservation);
            throw;
        }
    }

    private async Task<PooledSession> OpenAsync(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        Reservation reservation,
        CancellationToken cancellationToken)
    {
        try
        {
            var opened = await SessionOpener.OpenAsync(driver, options, cancellationToken).ConfigureAwait(false);
            return Create(owner, driver, opened.DbHandle, opened.ConnHandle, opened.Context, reservation);
        }
        catch
        {
            FreeSlot(reservation);
            throw;
        }
    }

    private bool MayWarmUp(SessionOptions options) =>
        _config.ExpirationTimeout != TimeSpan.Zero && !options.ReadsIdentityFromFile && !options.LoginMayNeedUser;

    private void WarmUp(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        int generation)
    {
        if (!MayWarmUp(options))
            return;

        int missing;
        lock (_gate)
        {
            if (_retired || generation != _generation)
                return;

            missing = Math.Min(_config.MinPoolSize, _config.MaxPoolSize) - _total;
            if (missing <= 0)
                return;

            _total += missing;
        }

        var target = new WarmUpTarget(owner, driver, options, generation);
        for (var i = 0; i < missing; i++)
            _ = Task.Run(() => WarmUpAsync(target, SessionOpener.CleanupToken));
    }

    private async Task WarmUpAsync(WarmUpTarget target, CancellationToken cancellationToken)
    {
        PooledSession session;
        try
        {
            var opened = await SessionOpener.OpenAsync(target.Driver, target.Options, cancellationToken)
                .ConfigureAwait(false);
            session = Create(
                target.Owner,
                target.Driver,
                opened.DbHandle,
                opened.ConnHandle,
                opened.Context,
                new Reservation(null, null, target.Generation, Counted: true, null));
        }
        catch (Exception exception)
        {
            try
            {
                var failure = SnowflakeException.FromCoreOrOriginal(exception);
                s_logger.SessionWarmUpFailed(failure.GetType().Name, failure.Message);
            }
            finally
            {
                FreeSlot();
            }

            return;
        }

        _ = session.BeginRelease();
        if (!TryKeep(session))
            SessionRelease.DiscardBegun(session, Complete);
    }

    private bool WaitForGrant(Waiter waiter)
    {
        try
        {
            return waiter.Completion.Task.Wait(_waitTimeout);
        }
        catch
        {
            GiveUp(waiter);
            throw;
        }
    }

    private async Task<bool> WaitForGrantAsync(Waiter waiter, CancellationToken cancellationToken)
    {
        try
        {
            using var stop = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            var delay = Task.Delay(_waitTimeout, stop.Token);
            var finished = await Task.WhenAny(waiter.Completion.Task, delay).ConfigureAwait(false);
            stop.Cancel();
            if (finished == waiter.Completion.Task)
                return true;

            cancellationToken.ThrowIfCancellationRequested();
            return false;
        }
        catch
        {
            GiveUp(waiter);
            throw;
        }
    }

    private Reservation Resolve(Waiter waiter, bool completed, string timeoutMessage)
    {
        if (!completed && TryAbandon(waiter))
            throw WaitTimedOut(timeoutMessage);

        var grant = waiter.Completion.Task.Result;
        if (grant.IsRejected)
            throw WaitTimedOut(timeoutMessage);

        return new Reservation(grant.Session, null, grant.Generation, Counted: true, null);
    }

    private bool TryAbandon(Waiter waiter)
    {
        lock (_gate)
        {
            if (waiter.Node is null)
                return false;

            _waiters.Remove(waiter.Node);
            waiter.Node = null;
            return true;
        }
    }

    private void GiveUp(Waiter waiter)
    {
        if (TryAbandon(waiter))
            return;

        var grant = waiter.Completion.Task.Result;
        if (grant.IsRejected)
            return;

        if (grant.Session is null)
        {
            FreeSlot();
            return;
        }

        if (grant.Session.BeginRelease() == ReleaseStart.Begun && !TryKeep(grant.Session))
            SessionRelease.DiscardBegun(grant.Session, Complete);
    }

    private bool TryKeep(PooledSession session)
    {
        lock (_gate)
        {
            _lastUsed = _now();
            if (_retired || !MayKeep(session) || session.Generation != _generation || !session.TryReturnToIdle())
                return false;

            var waiter = DequeueWaiter();
            if (waiter is null)
            {
                _idle.Enqueue(session);
                return true;
            }

            session.TryCheckOut();
            waiter.Completion.TrySetResult(new Grant(session, session.Generation));
            return true;
        }
    }

    private void Complete(PooledSession session)
    {
        session.CompleteRelease();
        if (session.Counted)
            FreeSlot();
    }

    private void FreeSlot(Reservation reservation)
    {
        if (reservation.Counted)
            FreeSlot();
    }

    private void FreeSlot()
    {
        lock (_gate)
        {
            _lastUsed = _now();
            ReleaseSlot();
        }
    }

    private void ReleaseSlot()
    {
        _total--;
        var waiter = DequeueWaiter();
        if (waiter is null)
            return;

        _total++;
        waiter.Completion.TrySetResult(new Grant(null, _generation));
    }

    private Waiter? DequeueWaiter()
    {
        var node = _waiters.First;
        if (node is null)
            return null;

        _waiters.RemoveFirst();
        node.Value.Node = null;
        return node.Value;
    }

    private List<PooledSession> DrainIdle()
    {
        var drained = new List<PooledSession>(_idle);
        _idle.Clear();
        foreach (var session in drained)
            session.TryCheckOut();

        return drained;
    }

    private void DiscardAll(IReadOnlyList<PooledSession>? sessions)
    {
        if (sessions is null)
            return;

        foreach (var session in sessions)
            Discard(session);
    }

    private PooledSession Create(
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        SessionContext context,
        Reservation reservation) =>
        new(owner, driver, dbHandle, connHandle, context, _now(), reservation.Counted)
        {
            Generation = reservation.Generation,
        };

    private readonly record struct Reservation(
        PooledSession? Session,
        Waiter? Waiter,
        int Generation,
        bool Counted,
        IReadOnlyList<PooledSession>? Unusable);

    private readonly record struct Grant(PooledSession? Session, int Generation, bool IsRejected = false)
    {
        internal static Grant Rejected => new(null, 0, IsRejected: true);
    }

    private sealed record WarmUpTarget(
        ISnowflakeDbConnectionPoolPartition Owner,
        IDatabaseDriverService Driver,
        SessionOptions Options,
        int Generation);

    private sealed class Waiter
    {
        internal TaskCompletionSource<Grant> Completion { get; } =
            new(TaskCreationOptions.RunContinuationsAsynchronously);

        internal LinkedListNode<Waiter>? Node { get; set; }
    }
}
