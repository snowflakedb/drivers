using Snowflake.Data.Core.Errors;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>One session checked out from a <see cref="SnowflakeDbConnectionPool"/>.</summary>
internal sealed class PooledSession
{
    private const int Open = 0;
    private const int Releasing = 1;
    private const int Released = 2;
    private const int DiscardRequested = 3;
    private const int Idle = 4;

    private int _releaseState = Open;
    private volatile bool _preventPooling;

    /// <summary>Creates a session owned by <paramref name="partition"/>.</summary>
    internal PooledSession(
        ISnowflakeDbConnectionPoolPartition partition,
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        SessionContext initialContext,
        TimeSpan openedAt,
        bool counted)
    {
        Partition = partition;
        Driver = driver;
        DbHandle = dbHandle;
        ConnHandle = connHandle;
        InitialContext = initialContext;
        OpenedAt = openedAt;
        Counted = counted;
    }

    /// <summary>The partition that created this session.</summary>
    internal ISnowflakeDbConnectionPoolPartition Partition { get; }

    /// <summary>The driver that opened this session.</summary>
    internal IDatabaseDriverService Driver { get; }

    /// <summary>The database handle for this session.</summary>
    internal DatabaseHandle DbHandle { get; }

    /// <summary>The connection handle for this session.</summary>
    internal ConnectionHandle ConnHandle { get; }

    /// <summary>The database, schema, warehouse, and role the session had right after it was opened.</summary>
    internal SessionContext InitialContext { get; }

    /// <summary>When this session was opened, as a reading of the <see cref="MonotonicClock"/> its source uses.</summary>
    internal TimeSpan OpenedAt { get; }

    /// <summary>True when this session is included in the partition's live count.</summary>
    internal bool Counted { get; }

    /// <summary>
    /// The partition generation this session was opened in. A session from an earlier generation is closed on release.
    /// </summary>
    internal int Generation { get; init; }

    /// <summary>
    /// True when this session is not kept on release: the connection excluded it from pooling, an operation on it found
    /// it unusable, or a close of it was attempted. Any thread may set it; an idle session with this flag is closed
    /// instead of handed out.
    /// </summary>
    internal bool PreventPooling
    {
        get => _preventPooling;
        set => _preventPooling = value;
    }

    /// <summary>True after a release has completed or the session was discarded. A released session is not released again.</summary>
    internal bool IsReleased => Volatile.Read(ref _releaseState) == Released;

    /// <summary>True while this session is checked out and no release or discard of it is running.</summary>
    internal bool IsCheckedOut => Volatile.Read(ref _releaseState) == Open;

    /// <summary>True while a source keeps this session in its idle list.</summary>
    internal bool IsIdle => Volatile.Read(ref _releaseState) == Idle;

    /// <summary>
    /// Starts a release when the session is checked out and no other release or discard is running. The result comes from
    /// the compare-and-swap that starts the release, so a caller decides from it rather than from a second read of a state
    /// that a failing release may have reset to checked out in between.
    /// </summary>
    internal ReleaseStart BeginRelease() => Interlocked.CompareExchange(ref _releaseState, Releasing, Open) switch
    {
        Open => ReleaseStart.Begun,
        Releasing or DiscardRequested => ReleaseStart.InProgress,
        _ => ReleaseStart.NotCheckedOut,
    };

    /// <summary>
    /// Excludes this session from pooling when <paramref name="failure"/>, the failure of an operation that ran on this
    /// session, shows that the session cannot be used again. The failure may arrive after the session was released.
    /// </summary>
    internal void OnOperationFailed(SnowflakeException failure)
    {
        if (ErrorClassification.EndsSession(failure))
            PreventPooling = true;
    }

    /// <summary>
    /// Starts a discard. Returns false when the session is already released, or when another release is running; that
    /// release then discards the session itself if it fails.
    /// </summary>
    internal bool TryBeginDiscard()
    {
        while (true)
        {
            var state = Interlocked.CompareExchange(ref _releaseState, Releasing, Open);
            if (state == Open)
                return true;

            if (state != Releasing || Interlocked.CompareExchange(ref _releaseState, DiscardRequested, Releasing) == Releasing)
                return false;
        }
    }

    /// <summary>
    /// Ends a release that was started with <see cref="BeginRelease"/> by keeping the session for reuse. Returns false,
    /// and leaves the release running, when a discard was requested while the release ran; the caller then closes the session.
    /// </summary>
    internal bool TryReturnToIdle() => Interlocked.CompareExchange(ref _releaseState, Idle, Releasing) == Releasing;

    /// <summary>Hands a session out of the idle list. Returns false when it is not idle.</summary>
    internal bool TryCheckOut() => Interlocked.CompareExchange(ref _releaseState, Open, Idle) == Idle;

    /// <summary>Ends a release that was started with <see cref="BeginRelease"/>. The session cannot be released again.</summary>
    internal void CompleteRelease() => Volatile.Write(ref _releaseState, Released);

    /// <summary>
    /// Ends a release that failed and leaves the session releasable again. Returns false, and leaves the release running,
    /// when a discard was requested while the release ran; the caller then discards the session.
    /// </summary>
    internal bool TryAbortRelease() => Interlocked.CompareExchange(ref _releaseState, Open, Releasing) == Releasing;
}
