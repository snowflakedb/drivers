using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>One session checked out from a <see cref="SnowflakeDbConnectionPool"/>.</summary>
internal sealed class PooledSession
{
    private int _released;

    /// <summary>Creates a session owned by <paramref name="partition"/>.</summary>
    internal PooledSession(
        ISnowflakeDbConnectionPoolPartition partition,
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        DateTimeOffset createdAt,
        bool counted)
    {
        Partition = partition;
        Driver = driver;
        DbHandle = dbHandle;
        ConnHandle = connHandle;
        CreatedAt = createdAt;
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

    /// <summary>When this session was opened.</summary>
    internal DateTimeOffset CreatedAt { get; }

    /// <summary>True when this session is included in the partition's live count.</summary>
    internal bool Counted { get; }

    /// <summary>True when the connection excluded this session from pooling after it was opened.</summary>
    internal bool PreventPooling { get; set; }

    /// <summary>True after a release has started. A second release does nothing.</summary>
    internal bool IsReleased => Volatile.Read(ref _released) != 0;

    /// <summary>Marks this session released. Returns false when a release already started.</summary>
    internal bool TryBeginRelease() => Interlocked.Exchange(ref _released, 1) == 0;
}
