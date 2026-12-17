using System.Data;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.ResultSet;

/// <summary>
/// Reads the results of a multi-statement query one statement at a time, behind the cursor of the statement
/// that is current.
/// </summary>
/// <remarks>
/// <para>
/// Starts positioned before the first statement; <see cref="NextResultAsync"/> closes any current result and opens the
/// next one with the child opener. Once the last result has been passed, no statement is current:
/// <see cref="GetHasRows"/>, <see cref="Read"/> and <see cref="NextResultAsync"/> return false,
/// <see cref="FieldCount"/> is 0, <see cref="RecordsAffected"/> is -1, <see cref="GetSchemaTable"/> returns an empty
/// table, and <see cref="IsClosed"/> stays false until <see cref="Close"/>. A child that fails to open leaves no
/// statement current, and the next <see cref="NextResultAsync"/> tries that child again.
/// </para>
/// <para>
/// <see cref="QueryId"/> is the current statement's, or the parent query's when none is current.
/// <see cref="Close"/> closes the current result; the column metadata of that result stays available.
/// A lock serializes <see cref="Close"/> with moving between results; a child opened while the result set closes is
/// closed, and an overlapping <see cref="NextResultAsync"/> fails with <see cref="SFError.DATA_READER_FETCH_IN_PROGRESS"/>.
/// </para>
/// </remarks>
internal sealed class SnowflakeMultiStatementResultSet : ISnowflakeResultSet
{
    private readonly string _parentQueryId;
    private readonly IReadOnlyList<string> _queryIds;
    private readonly Func<string, CancellationToken, Task<ISnowflakeResultSet>> _openChild;
    private readonly ILogger<SnowflakeMultiStatementResultSet> _logger;
    private readonly LockObject _gate = new();

    private ISnowflakeResultSet? _current;
    private DataTable? _emptySchemaTable;
    private int _nextIndex;
    private bool _advancing;
    private bool _closed;

    /// <param name="parentQueryId">The query ID of the multi-statement query itself.</param>
    /// <param name="queryIds">The query IDs of the child statements, in order.</param>
    /// <param name="openChild">Opens the result of the statement with the given query ID; the result set takes ownership of it.</param>
    /// <param name="logger">Receives diagnostics for cleanup failures.</param>
    internal SnowflakeMultiStatementResultSet(
        string parentQueryId,
        IReadOnlyList<string> queryIds,
        Func<string, CancellationToken, Task<ISnowflakeResultSet>> openChild,
        ILogger<SnowflakeMultiStatementResultSet> logger)
    {
        _parentQueryId = parentQueryId;
        _queryIds = queryIds;
        _openChild = openChild;
        _logger = logger;
    }

    public string QueryId => Snapshot()?.QueryId ?? _parentQueryId;

    public int RecordsAffected => Snapshot()?.RecordsAffected ?? -1;

    public int FieldCount => Snapshot()?.FieldCount ?? 0;

    public bool IsClosed
    {
        get
        {
            lock (_gate)
                return _closed;
        }
    }

    public bool GetHasRows() => SnapshotOpen()?.GetHasRows() ?? false;

    public bool Read() => SnapshotOpenOrThrow()?.Read() ?? false;

    public bool TryAdvanceWithinBatch() => SnapshotOpenOrThrow()?.TryAdvanceWithinBatch() ?? false;

    public Task<bool> ReadNextBatchAsync(CancellationToken cancellationToken)
    {
        var current = SnapshotOpenOrThrow();
        return current is null ? Task.FromResult(false) : current.ReadNextBatchAsync(cancellationToken);
    }

    public bool NextResult()
    {
        using var cancellation = new CancellationTokenSource();
        return SyncOverAsync.Wait(NextResultAsync(cancellation.Token));
    }

    public async Task<bool> NextResultAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        ISnowflakeResultSet? previous;
        string? nextQueryId;
        lock (_gate)
        {
            ThrowIfClosed();
            if (_advancing)
                throw new SnowflakeDriverException(SFError.DATA_READER_FETCH_IN_PROGRESS, _parentQueryId);

            previous = _current;
            _current = null;
            nextQueryId = _nextIndex < _queryIds.Count ? _queryIds[_nextIndex] : null;
            if (nextQueryId is not null)
                _advancing = true;
        }

        CloseQuietly(previous);
        if (nextQueryId is null)
            return false;

        ISnowflakeResultSet child;
        try
        {
            child = await _openChild(nextQueryId, cancellationToken).ConfigureAwait(false);
        }
        catch
        {
            lock (_gate)
                _advancing = false;
            throw;
        }

        bool closed;
        lock (_gate)
        {
            _advancing = false;
            closed = _closed;
            if (!closed)
            {
                _current = child;
                _nextIndex++;
            }
        }

        if (closed)
        {
            CloseQuietly(child);
            throw new SnowflakeDriverException(SFError.DATA_READER_ALREADY_CLOSED, _parentQueryId);
        }

        return true;
    }

    public int GetOrdinal(string name) =>
        Snapshot()?.GetOrdinal(name) ?? throw new SnowflakeDriverException(SFError.COLUMN_INDEX_OUT_OF_BOUND, _parentQueryId, name);

    public string GetName(int ordinal) =>
        (Snapshot() ?? throw OutOfRange(ordinal)).GetName(ordinal);

    public string GetDataTypeName(int ordinal) =>
        (Snapshot() ?? throw OutOfRange(ordinal)).GetDataTypeName(ordinal);

    public Type GetFieldType(int ordinal) =>
        (Snapshot() ?? throw OutOfRange(ordinal)).GetFieldType(ordinal);

    public bool HasNestedFields(int ordinal) =>
        (Snapshot() ?? throw OutOfRange(ordinal)).HasNestedFields(ordinal);

    public DataTable GetSchemaTable()
    {
        var current = Snapshot();
        if (current is not null)
            return current.GetSchemaTable();

        lock (_gate)
            return _emptySchemaTable ??= new DataTable();
    }

    public bool IsDBNull(int ordinal) => ActiveChild().IsDBNull(ordinal);

    public object GetValue(int ordinal) => ActiveChild().GetValue(ordinal);

    public T? GetFieldValue<T>(int ordinal) => ActiveChild().GetFieldValue<T>(ordinal);

    public long GetBytes(int ordinal, long dataOffset, byte[]? buffer, int bufferOffset, int length) =>
        ActiveChild().GetBytes(ordinal, dataOffset, buffer, bufferOffset, length);

    public long GetChars(int ordinal, long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        ActiveChild().GetChars(ordinal, dataOffset, buffer, bufferOffset, length);

    public void Close()
    {
        ISnowflakeResultSet? current;
        lock (_gate)
        {
            if (_closed)
                return;

            _closed = true;
            current = _current;
        }

        current?.Close();
    }

    public void Dispose() => Close();

    private void CloseQuietly(ISnowflakeResultSet? resultSet)
    {
        if (resultSet is null)
            return;

        try
        {
            resultSet.Close();
        }
        catch (Exception ex)
        {
            _logger.LogWarning(ex, "Closing a previous child result set of query {QueryId} failed; continuing.", _parentQueryId);
        }
    }

    private ISnowflakeResultSet? Snapshot()
    {
        lock (_gate)
            return _current;
    }

    private ISnowflakeResultSet? SnapshotOpen()
    {
        lock (_gate)
            return _closed ? null : _current;
    }

    private ISnowflakeResultSet? SnapshotOpenOrThrow()
    {
        lock (_gate)
        {
            ThrowIfClosed();
            return _current;
        }
    }

    private ISnowflakeResultSet ActiveChild()
    {
        lock (_gate)
        {
            ThrowIfClosed();
            return _current ?? throw new SnowflakeDriverException(SFError.DATA_READER_NO_CURRENT_ROW, _parentQueryId);
        }
    }

    private void ThrowIfClosed()
    {
        if (_closed)
            throw new SnowflakeDriverException(SFError.DATA_READER_ALREADY_CLOSED, _parentQueryId);
    }

    private SnowflakeDriverException OutOfRange(int ordinal) =>
        new(SFError.COLUMN_INDEX_OUT_OF_BOUND, _parentQueryId, ordinal);
}
