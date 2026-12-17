using System.Data;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using NSubstitute.ExceptionExtensions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.ResultSet;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class SnowflakeMultiStatementResultSetTest
{
    private const string ParentQueryId = "01bf4a3e-0000-2c4f-0000-00a1b2c3d4e0";
    private const string FirstQueryId = "01bf4a3e-0001-2c4f-0000-00a1b2c3d4e1";
    private const string SecondQueryId = "01bf4a3e-0002-2c4f-0000-00a1b2c3d4e2";
    private const string ThirdQueryId = "01bf4a3e-0003-2c4f-0000-00a1b2c3d4e3";

    private readonly Dictionary<string, ISnowflakeResultSet> _children = [];
    private readonly List<(string QueryId, CancellationToken Token)> _opened = [];

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeforeTheFirstNextResultNothingIsOpenedAndOnlyTheFirstOpensWhenAsked()
    {
        Child(FirstQueryId, fieldCount: 2, recordsAffected: 5);
        Child(SecondQueryId);
        using var resultSet = UnopenedMultiResultSet(FirstQueryId, SecondQueryId);

        Assert.Equal(ParentQueryId, resultSet.QueryId);
        Assert.Equal(0, resultSet.FieldCount);
        Assert.Equal(-1, resultSet.RecordsAffected);
        Assert.Empty(_opened);

        Assert.True(resultSet.NextResult());
        Assert.Equal([FirstQueryId], _opened.Select(x => x.QueryId));
        Assert.Equal(FirstQueryId, resultSet.QueryId);
        Assert.Equal(2, resultSet.FieldCount);
        Assert.Equal(5, resultSet.RecordsAffected);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RowsAndValuesComeFromTheCurrentResult()
    {
        var first = Child(FirstQueryId);
        var byteBuffer = new byte[4];
        var charBuffer = new char[3];
        first.GetHasRows().Returns(true);
        first.Read().Returns(true, false);
        first.TryAdvanceWithinBatch().Returns(true);
        first.GetValue(1).Returns(7L);
        first.IsDBNull(1).Returns(false);
        first.GetFieldValue<string>(1).Returns("seven");
        first.GetBytes(1, 2, byteBuffer, 0, 4).Returns(4);
        first.GetChars(2, 1, charBuffer, 0, 3).Returns(3);
        first.GetName(1).Returns("ID");
        first.GetDataTypeName(1).Returns("FIXED");
        first.HasNestedFields(3).Returns(true);
        first.GetFieldType(1).Returns(typeof(long));
        first.GetOrdinal("id").Returns(1);
        using var resultSet = OpenedMultiResultSet(FirstQueryId);

        Assert.True(resultSet.GetHasRows());
        Assert.True(resultSet.Read());
        Assert.False(resultSet.Read());
        Assert.True(resultSet.TryAdvanceWithinBatch());
        Assert.Equal(7L, resultSet.GetValue(1));
        Assert.False(resultSet.IsDBNull(1));
        Assert.Equal("seven", resultSet.GetFieldValue<string>(1));
        Assert.Equal(4, resultSet.GetBytes(1, 2, byteBuffer, 0, 4));
        Assert.Equal(3, resultSet.GetChars(2, 1, charBuffer, 0, 3));
        Assert.Equal("ID", resultSet.GetName(1));
        Assert.Equal("FIXED", resultSet.GetDataTypeName(1));
        Assert.True(resultSet.HasNestedFields(3));
        Assert.Equal(typeof(long), resultSet.GetFieldType(1));
        Assert.Equal(1, resultSet.GetOrdinal("id"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ReadNextBatchAsyncIsForwardedToTheCurrentResultAsync()
    {
        var first = Child(FirstQueryId);
        using var cancellation = new CancellationTokenSource();
        first.ReadNextBatchAsync(cancellation.Token).Returns(Task.FromResult(true));
        using var resultSet = OpenedMultiResultSet(FirstQueryId);

        Assert.True(await resultSet.ReadNextBatchAsync(cancellation.Token).ConfigureAwait(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NextResultClosesTheCurrentResultAndOpensTheNextOne()
    {
        var first = Child(FirstQueryId);
        var second = Child(SecondQueryId, fieldCount: 3);
        using var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId);
        _opened.Clear();

        Assert.True(resultSet.NextResult());

        first.Received(1).Close();
        Assert.Equal([SecondQueryId], _opened.Select(x => x.QueryId));
        Assert.Equal(SecondQueryId, resultSet.QueryId);
        Assert.Equal(3, resultSet.FieldCount);
        second.DidNotReceive().Close();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task NextResultAsyncOpensTheChildrenInOrderWithTheCallersTokenAsync()
    {
        Child(FirstQueryId);
        Child(SecondQueryId);
        Child(ThirdQueryId);
        using var cancellation = new CancellationTokenSource();
        using var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId, ThirdQueryId);
        _opened.Clear();

        Assert.True(await resultSet.NextResultAsync(cancellation.Token).ConfigureAwait(false));
        Assert.Equal(SecondQueryId, resultSet.QueryId);
        Assert.True(await resultSet.NextResultAsync(cancellation.Token).ConfigureAwait(false));
        Assert.Equal(ThirdQueryId, resultSet.QueryId);

        Assert.Equal([SecondQueryId, ThirdQueryId], _opened.Select(x => x.QueryId));
        Assert.All(_opened, opened => Assert.Equal(cancellation.Token, opened.Token));
        _children[SecondQueryId].Received(1).Close();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task NextResultContinuesWhenClosingThePreviousResultThrowsAsync()
    {
        var first = Child(FirstQueryId);
        first.When(child => child.Close()).Do(_ => throw new InvalidOperationException("close failed"));
        Child(SecondQueryId, fieldCount: 2, recordsAffected: 7);
        using var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId);

        Assert.True(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        Assert.Equal(SecondQueryId, resultSet.QueryId);
        Assert.Equal(2, resultSet.FieldCount);
        Assert.Equal(7, resultSet.RecordsAffected);
        Assert.False(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AfterTheLastResultNoStatementIsCurrentButTheResultSetStaysOpenAsync()
    {
        var first = Child(FirstQueryId, fieldCount: 2, recordsAffected: 4);
        using var resultSet = OpenedMultiResultSet(FirstQueryId);

        Assert.False(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        first.Received(1).Close();
        Assert.False(resultSet.IsClosed);
        Assert.False(resultSet.GetHasRows());
        Assert.False(resultSet.Read());
        Assert.False(resultSet.TryAdvanceWithinBatch());
        Assert.False(await resultSet.ReadNextBatchAsync(CancellationToken.None).ConfigureAwait(false));
        Assert.False(resultSet.NextResult());
        Assert.False(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));
        Assert.Equal(ParentQueryId, resultSet.QueryId);
        Assert.Equal(0, resultSet.FieldCount);
        Assert.Equal(-1, resultSet.RecordsAffected);
        var emptySchema = resultSet.GetSchemaTable();
        Assert.Empty(emptySchema.Columns);
        Assert.Same(emptySchema, resultSet.GetSchemaTable());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AfterTheLastResultColumnAndValueReadsFailAsync()
    {
        Child(FirstQueryId);
        using var resultSet = OpenedMultiResultSet(FirstQueryId);
        await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(SFError.COLUMN_INDEX_OUT_OF_BOUND, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetName(0)).Error);
        Assert.Equal(SFError.COLUMN_INDEX_OUT_OF_BOUND, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetDataTypeName(0)).Error);
        Assert.Equal(SFError.COLUMN_INDEX_OUT_OF_BOUND, Assert.Throws<SnowflakeDriverException>(() => resultSet.HasNestedFields(0)).Error);
        Assert.Equal(SFError.COLUMN_INDEX_OUT_OF_BOUND, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetFieldType(0)).Error);
        Assert.Equal(SFError.COLUMN_INDEX_OUT_OF_BOUND, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetOrdinal("ID")).Error);
        Assert.Equal(SFError.DATA_READER_NO_CURRENT_ROW, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetValue(0)).Error);
        Assert.Equal(SFError.DATA_READER_NO_CURRENT_ROW, Assert.Throws<SnowflakeDriverException>(() => resultSet.IsDBNull(0)).Error);
        Assert.Equal(SFError.DATA_READER_NO_CURRENT_ROW, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetFieldValue<int>(0)).Error);
        Assert.Equal(SFError.DATA_READER_NO_CURRENT_ROW, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetBytes(0, 0, null, 0, 0)).Error);
        Assert.Equal(SFError.DATA_READER_NO_CURRENT_ROW, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetChars(0, 0, null, 0, 0)).Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AQueryWithoutStatementsHasNothingCurrent()
    {
        using var resultSet = UnopenedMultiResultSet();

        Assert.Equal(ParentQueryId, resultSet.QueryId);
        Assert.Equal(0, resultSet.FieldCount);
        Assert.Equal(-1, resultSet.RecordsAffected);
        Assert.Empty(resultSet.GetSchemaTable().Columns);
        Assert.Same(resultSet.GetSchemaTable(), resultSet.GetSchemaTable());
        Assert.False(resultSet.GetHasRows());
        Assert.False(resultSet.Read());
        Assert.False(resultSet.NextResult());
        Assert.False(resultSet.IsClosed);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CloseClosesTheCurrentResultOnceAndKeepsItsMetadata()
    {
        var first = Child(FirstQueryId, fieldCount: 2);
        first.GetName(0).Returns("ID");
        var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId);
        _opened.Clear();

        resultSet.Close();
        resultSet.Dispose();

        first.Received(1).Close();
        Assert.True(resultSet.IsClosed);
        Assert.Equal(2, resultSet.FieldCount);
        Assert.Equal("ID", resultSet.GetName(0));
        Assert.False(resultSet.GetHasRows());
        Assert.Empty(_opened);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ARowCursorMoveOrNextResultOnAClosedResultSetFailsAsync()
    {
        Child(FirstQueryId);
        var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId);
        _opened.Clear();
        resultSet.Close();

        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, Assert.Throws<SnowflakeDriverException>(() => resultSet.Read()).Error);
        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, Assert.Throws<SnowflakeDriverException>(() => resultSet.TryAdvanceWithinBatch()).Error);
        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, Assert.Throws<SnowflakeDriverException>(() => resultSet.GetValue(0)).Error);
        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, Assert.Throws<SnowflakeDriverException>(() => resultSet.NextResult()).Error);
        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => resultSet.NextResultAsync(CancellationToken.None)).ConfigureAwait(false);
        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, exception.Error);
        Assert.Empty(_opened);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AChildOpenedWhileTheResultSetClosesIsClosedAsync()
    {
        var first = Child(FirstQueryId);
        var second = Substitute.For<ISnowflakeResultSet>();
        var opening = new TaskCompletionSource<ISnowflakeResultSet>();
        var resultSet = new SnowflakeMultiStatementResultSet(
            ParentQueryId,
            [FirstQueryId, SecondQueryId],
            (queryId, _) => queryId == FirstQueryId ? Task.FromResult(first) : opening.Task,
            NullLogger<SnowflakeMultiStatementResultSet>.Instance);
        Assert.True(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        var next = resultSet.NextResultAsync(CancellationToken.None);
        resultSet.Close();
        opening.SetResult(second);

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => next).ConfigureAwait(false);
        Assert.Equal(SFError.DATA_READER_ALREADY_CLOSED, exception.Error);
        second.Received(1).Close();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnOverlappingNextResultAsyncFailsWithFetchInProgressAsync()
    {
        var first = Child(FirstQueryId);
        var second = Child(SecondQueryId, recordsAffected: 3);
        var opening = new TaskCompletionSource<ISnowflakeResultSet>();
        var openSecondCalls = 0;
        using var resultSet = new SnowflakeMultiStatementResultSet(
            ParentQueryId,
            [FirstQueryId, SecondQueryId],
            (queryId, _) =>
            {
                if (queryId == FirstQueryId)
                    return Task.FromResult(first);

                openSecondCalls++;
                return opening.Task;
            },
            NullLogger<SnowflakeMultiStatementResultSet>.Instance);
        Assert.True(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        var inFlight = resultSet.NextResultAsync(CancellationToken.None);
        var overlapping = await Assert.ThrowsAsync<SnowflakeDriverException>(() => resultSet.NextResultAsync(CancellationToken.None)).ConfigureAwait(false);
        Assert.Equal(SFError.DATA_READER_FETCH_IN_PROGRESS, overlapping.Error);

        opening.SetResult(second);
        Assert.True(await inFlight.ConfigureAwait(false));
        Assert.Equal(1, openSecondCalls);
        Assert.Equal(SecondQueryId, resultSet.QueryId);
        Assert.Equal(3, resultSet.RecordsAffected);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AChildThatFailsToOpenLeavesNothingCurrentAndIsTriedAgainAsync()
    {
        var first = Child(FirstQueryId);
        var second = Substitute.For<ISnowflakeResultSet>();
        var attempts = 0;
        var resultSet = new SnowflakeMultiStatementResultSet(
            ParentQueryId,
            [FirstQueryId, SecondQueryId],
            (queryId, _) =>
            {
                if (queryId == FirstQueryId)
                    return Task.FromResult(first);

                return ++attempts == 1
                    ? Task.FromException<ISnowflakeResultSet>(new SnowflakeDriverException(SFError.INTERNAL_ERROR, SecondQueryId, "boom"))
                    : Task.FromResult(second);
            },
            NullLogger<SnowflakeMultiStatementResultSet>.Instance);
        Assert.True(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        await Assert.ThrowsAsync<SnowflakeDriverException>(() => resultSet.NextResultAsync(CancellationToken.None)).ConfigureAwait(false);
        Assert.False(resultSet.Read());
        Assert.True(await resultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));

        first.Received(1).Close();
        Assert.Equal(2, attempts);
        second.QueryId.Returns(SecondQueryId);
        Assert.Equal(SecondQueryId, resultSet.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledTokenStopsNextResultBeforeAnythingChangesAsync()
    {
        var first = Child(FirstQueryId);
        Child(SecondQueryId);
        using var resultSet = OpenedMultiResultSet(FirstQueryId, SecondQueryId);
        _opened.Clear();
        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => resultSet.NextResultAsync(cancellation.Token)).ConfigureAwait(false);

        first.DidNotReceive().Close();
        Assert.Empty(_opened);
        Assert.Equal(FirstQueryId, resultSet.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheSchemaTableComesFromTheCurrentResult()
    {
        var first = Child(FirstQueryId);
        var table = new DataTable();
        first.GetSchemaTable().Returns(table);
        using var resultSet = OpenedMultiResultSet(FirstQueryId);

        Assert.Same(table, resultSet.GetSchemaTable());
    }

    private ISnowflakeResultSet Child(string queryId, int fieldCount = 1, int recordsAffected = -1)
    {
        var child = Substitute.For<ISnowflakeResultSet>();
        child.QueryId.Returns(queryId);
        child.FieldCount.Returns(fieldCount);
        child.RecordsAffected.Returns(recordsAffected);
        _children[queryId] = child;
        return child;
    }

    private SnowflakeMultiStatementResultSet UnopenedMultiResultSet(params string[] queryIds) =>
        new(ParentQueryId, queryIds, (queryId, token) =>
        {
            _opened.Add((queryId, token));
            return Task.FromResult(_children[queryId]);
        }, NullLogger<SnowflakeMultiStatementResultSet>.Instance);

    private SnowflakeMultiStatementResultSet OpenedMultiResultSet(params string[] queryIds)
    {
        var resultSet = UnopenedMultiResultSet(queryIds);
        Assert.True(resultSet.NextResult());
        return resultSet;
    }
}
