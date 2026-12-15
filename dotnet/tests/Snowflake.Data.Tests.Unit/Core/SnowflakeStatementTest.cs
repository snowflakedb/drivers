using System.Data;
using System.Data.Common;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.ResultSet;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;
using Snowflake.Data.Interop.Extensions;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class SnowflakeStatementTest
{
    private const string ExecutedQueryId = "01bf4a3e-0001-2c4f-0000-00a1b2c3d4e5";
    private const string FailedQueryId = "01bf4a3e-0002-2c4f-0000-00a1b2c3d4e6";
    private const string FirstChild = "01bf4a3e-0011-2c4f-0000-00a1b2c3d411";
    private const string SecondChild = "01bf4a3e-0012-2c4f-0000-00a1b2c3d412";
    private const string ThirdChild = "01bf4a3e-0013-2c4f-0000-00a1b2c3d413";
    private const string Sql = "INSERT INTO t VALUES (1)";
    private const string PutSql = "PUT file://data.csv @~ AUTO_COMPRESS=FALSE";
    private const int UploadChunkSize = 8 * 1024 * 1024;

    private readonly IConnectionHandleWrapper _connection;
    private readonly IDatabaseDriverService _driver;
    private readonly IQueryStatusPoller _poller;
    private readonly ILogger<SnowflakeStatement> _logger;
    private readonly SnowflakeStatement _statement;
    private readonly IResultSetInterpreter _statementInterpreter;
    private readonly IResultSetReaderFactory _readerFactory;
    private readonly DbDataReader _reader;

    private static readonly ConnectionHandle ConnHandle = new() { Id = 2, Magic = 202 };
    private static readonly StatementHandle StmtHandle = new() { Id = 3, Magic = 303 };
    private static readonly ResultSetHandle ResultHandle = new() { Id = 4, Magic = 404 };
    private static readonly Apache.Arrow.Schema BatchSchema = UnitBatches.Batch(UnitBatches.Int64(1)).Schema;
    private static readonly QueryId AsyncQueryId = QueryId.Parse("01bf4a3e-0003-2c4f-0000-00a1b2c3d4e7");
    private static readonly SnowflakeStatementCtx PlainCtx = new(Sql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None);
    private static readonly byte[] BindingsJson = Encoding.UTF8.GetBytes("""{"1":{"type":"FIXED","value":"1"}}""");
    private static readonly ParameterBindings ScalarBindings = Bindings(new SnowflakeDbParameter { ParameterName = "1", DbType = DbType.Int32, Value = 1 });
    private static readonly ParameterBindings TwoRowsOfTwoParameters = Bindings(
        new SnowflakeDbParameter { ParameterName = "1", DbType = DbType.Int32, Value = new[] { 1, 2 } },
        new SnowflakeDbParameter { ParameterName = "2", DbType = DbType.String, Value = new[] { "a", "b" } });
    private static readonly byte[] TwoRowsOfTwoParametersJson = Encoding.UTF8.GetBytes("""{"1":{"type":"FIXED","value":["1","2"]},"2":{"type":"TEXT","value":["a","b"]}}""");
    private static readonly byte[] TwoRowsOfTwoParametersCsv = Encoding.UTF8.GetBytes("\"1\",\"a\"\n\"2\",\"b\"\n");
    private static readonly ParameterBindings TimestampLtzRows = Bindings(
        new SnowflakeDbParameter("1", SFDataType.TIMESTAMP_LTZ)
        {
            Value = new[] { new DateTimeOffset(2024, 2, 29, 13, 45, 30, TimeSpan.FromHours(2)), new DateTimeOffset(2024, 7, 1, 12, 0, 0, TimeSpan.Zero) },
        });
    private static readonly UploadStreamHandle UploadHandle = new() { Id = 5, Magic = 505 };

    public SnowflakeStatementTest()
    {
        _connection = Substitute.For<IConnectionHandleWrapper>();
        _connection.ConnHandle.Returns(ConnHandle);
        _statementInterpreter = Substitute.For<IResultSetInterpreter>();
        _driver = Substitute.For<IDatabaseDriverService>();
        _driver.StatementNewAsync(Arg.Any<StatementNewRequest>(), Arg.Any<CancellationToken>())
            .Returns(new StatementNewResponse { StmtHandle = StmtHandle });
        _poller = Substitute.For<IQueryStatusPoller>();
        _logger = Substitute.For<ILogger<SnowflakeStatement>>();
        _reader = Substitute.For<DbDataReader>();
        _readerFactory = Substitute.For<IResultSetReaderFactory>();
        _readerFactory.Create(default!, default!, default, default!, default).ReturnsForAnyArgs(_reader);
        _readerFactory.CreateForSchemaOnly(default!).ReturnsForAnyArgs(_reader);

        _statement = new SnowflakeStatement(_connection, _statementInterpreter, _poller, _driver, _readerFactory, _logger);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteNonQueryReturnsRowsAffectedAndReleasesBothHandles()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId, rowsAffected: 5));
        _statementInterpreter.CalculateUpdateCount(Arg.Is<ResultSetDescriptor>(descriptor => descriptor.RowsAffected == 5)).Returns(5);

        var count = _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.Equal(5, count);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        Received.InOrder(() =>
        {
            _driver.StatementNewAsync(Arg.Is<StatementNewRequest>(request => request.ConnHandle.Equals(ConnHandle)), Arg.Any<CancellationToken>());
            _driver.StatementSetSqlQueryAsync(Arg.Is<StatementSetSqlQueryRequest>(request => request.StmtHandle.Equals(StmtHandle) && request.Query == Sql), Arg.Any<CancellationToken>());
            _driver.StatementExecuteQueryAsync(Arg.Is<StatementExecuteQueryRequest>(request => request.StmtHandle.Equals(StmtHandle)), Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
            _driver.StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
        });
        _ = _driver.DidNotReceiveWithAnyArgs().StatementSetOptionsAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteNonQuerySendsTheQueryTagAsTheOnlyStatementOption()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));

        _statement.ExecuteNonQuery(PlainCtx with { QueryTag = "nightly-load" }, null);

        _ = _driver.Received(1).StatementSetOptionsAsync(
            Arg.Is<StatementSetOptionsRequest>(request =>
                request.StmtHandle.Equals(StmtHandle)
                && request.Options.Count == 1
                && request.Options["query_tag"].StringValue == "nightly-load"),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0L)]
    [InlineData(2L)]
    public void ExecuteNonQuerySendsTheMultiStatementCountAsAStatementOption(long count)
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));
        var parameters = new SnowflakeDbParameterCollection
        {
            new SnowflakeDbParameter { ParameterName = ParameterBindings.MultiStatementCountParameterName, DbType = DbType.Int64, Value = count },
        };

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = ParameterBindings.Resolve(parameters) }, null);

        _ = _driver.Received(1).StatementSetOptionsAsync(
            Arg.Is<StatementSetOptionsRequest>(request =>
                request.Options.Count == 1
                && request.Options["multi_statement_count"].IntValue == count),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ExecuteInAsyncModeSendsAsyncExecutionWithTheQueryTagAndReturnsTheQueryIdAsync()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));

        var queryId = await _statement.ExecuteInAsyncModeAsync(PlainCtx with { QueryTag = "nightly-load" }, CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(ExecutedQueryId, queryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _ = _driver.Received(1).StatementSetOptionsAsync(
            Arg.Is<StatementSetOptionsRequest>(request =>
                request.Options.Count == 2
                && request.Options["async_execution"].BoolValue
                && request.Options["query_tag"].StringValue == "nightly-load"),
            Arg.Any<CancellationToken>());
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
        _driver.Received(1).StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ServerErrorDuringExecutionIsMappedAndReleasesTheStatementAsync()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<ExecuteQueryResponse>(ServerError("SQL compilation error", 1003, FailedQueryId)));

        var exception = await Assert.ThrowsAsync<SnowflakeServerException>(
            () => _statement.ExecuteNonQueryAsync(PlainCtx, null, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal("SQL compilation error", exception.Message);
        Assert.Equal(FailedQueryId, exception.QueryId);
        Assert.Equal(FailedQueryId, _statement.LastQueryId);
        _driver.DidNotReceiveWithAnyArgs().ResultSetRelease(default!);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailureWhileConfiguringTheStatementReleasesItWithoutExecuting()
    {
        _driver.StatementSetSqlQueryAsync(Arg.Any<StatementSetSqlQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<StatementSetSqlQueryResponse>(new ServiceException(new DriverException { Message = "rejected" })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        _ = _driver.DidNotReceiveWithAnyArgs().StatementExecuteQueryAsync(default!, default);
        _driver.Received(1).StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutionOnAConnectionThatIsNotOpenFailsWithoutCallingCore()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, exception.Error);
        Assert.Empty(_driver.ReceivedCalls());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CarrierRaisedInsideTheStatementKeepsTheStackTraceOfItsThrowSite()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Contains("GetConnectionHandle", exception.StackTrace);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnexpectedExceptionFromACollaboratorReachesTheCallerAsTheSameInstance()
    {
        var bug = new InvalidOperationException("interpreter bug");
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(SingleResult(ExecutedQueryId));
        _statementInterpreter.CalculateUpdateCount(Arg.Any<ResultSetDescriptor>()).Returns(_ => throw bug);

        var exception = Assert.Throws<InvalidOperationException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Same(bug, exception);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StatusLookupOnAClosedConnectionCarriesTheRequestedQueryId()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetQueryStatus(AsyncQueryId));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        Assert.Contains("GetConnectionHandle", exception.StackTrace);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransportFailureDuringAStatusLookupCarriesTheRequestedQueryId()
    {
        _poller.FetchStatusAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException<QueryStatus>(new TransportException("transport down")));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetQueryStatus(AsyncQueryId));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        Assert.IsType<TransportException>(exception.InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CarrierThatAlreadyNamesAQueryKeepsItsQueryId()
    {
        var unknownStatus = new SnowflakeDriverException(SFError.UNKNOWN_QUERY_STATUS, FailedQueryId);
        _poller.FetchStatusAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException<QueryStatus>(unknownStatus));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetQueryStatus(AsyncQueryId));

        Assert.Same(unknownStatus, exception);
        Assert.Equal(FailedQueryId, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CarrierWithoutAQueryIdFromTheWaitIsEnrichedWithTheRequestedOne()
    {
        var closed = new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);
        _poller.WaitUntilFinishedAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException(closed));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, null));

        Assert.Same(closed, exception);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnexpectedResultKeepsTheStackTraceOfItsThrowSiteAndReleasesTheStatement()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ExecuteQueryResponse());

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Contains("UnexpectedResult", exception.StackTrace);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteNonQuerySumsTheUpdateCountsOfTheStatementsAndReleasesEveryResultSet()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: 2);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 3);
        UpdateCountsAreTheRowsAffected();

        var count = _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.Equal(5, count);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        Received.InOrder(() =>
        {
            _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>());
            _driver.ConnectionGetResultSetAsync(Arg.Is<ConnectionGetResultSetRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.QueryId == FirstChild), Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Id == 11));
            _driver.ConnectionGetResultSetAsync(Arg.Is<ConnectionGetResultSetRequest>(request => request.QueryId == SecondChild), Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Id == 12));
            _driver.StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ExecuteNonQueryAsyncSumsTheUpdateCountsOfTheStatementsAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: 2);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 3);
        UpdateCountsAreTheRowsAffected();

        var count = await _statement.ExecuteNonQueryAsync(PlainCtx, null, CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(5, count);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteNonQueryOfAMultiStatementQueryWithoutStatementsIsZero()
    {
        ServeMulti(MultiResult(ExecutedQueryId));

        var count = _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.Equal(0, count);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetResultSetAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ANegativeUpdateCountMakesTheTotalMinusOneAndStopsFetching()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: 2);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 3);
        _statementInterpreter.CalculateUpdateCount(Arg.Any<ResultSetDescriptor>()).Returns(-1);

        var count = _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.Equal(-1, count);
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Id == 11));
        _ = _driver.DidNotReceive().ConnectionGetResultSetAsync(Arg.Is<ConnectionGetResultSetRequest>(request => request.QueryId == SecondChild), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ATotalAboveTheIntegerRangeIsMinusOne()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: int.MaxValue);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 1);
        UpdateCountsAreTheRowsAffected();

        Assert.Equal(-1, _statement.ExecuteNonQuery(PlainCtx, null));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ATotalAtTheIntegerLimitIsReturned()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: int.MaxValue - 1);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 1);
        UpdateCountsAreTheRowsAffected();

        Assert.Equal(int.MaxValue, _statement.ExecuteNonQuery(PlainCtx, null));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AStatementResultThatCannotBeFetchedFailsExecuteNonQueryWithItsQueryId()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new ServiceException(new DriverException { Message = "result expired", VendorCode = 2003 })));

        var exception = Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal("result expired", exception.Message);
        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AStatementResultErrorWithChildQueryIdKeepsTheParentOnLastQueryIdDuringExecuteNonQuery()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(ServerError("result expired", 2003, FirstChild)));

        var exception = Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteReaderOpensOnlyTheFirstStatementAndHandsTheRestToTheReader()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild, ThirdChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: 2);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        var first = Substitute.For<ISnowflakeResultSet>();
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(first);
        _statementInterpreter.CalculateRecordsAffected(Arg.Any<ResultSetDescriptor>()).Returns(2);
        IReadOnlyList<string>? passedQueryIds = null;
        ISnowflakeResultSet? wrapped = null;
        _readerFactory.CreateMultiResultSet(default!, default!, default!).ReturnsForAnyArgs(call =>
        {
            passedQueryIds = call.ArgAt<IReadOnlyList<string>>(1);
            return new SnowflakeMultiStatementResultSet(
                call.ArgAt<string>(0),
                passedQueryIds,
                call.ArgAt<Func<string, CancellationToken, Task<ISnowflakeResultSet>>>(2),
                NullLogger<SnowflakeMultiStatementResultSet>.Instance);
        });
        _readerFactory.Create(Arg.Any<ISnowflakeResultSet>()).Returns(call =>
        {
            wrapped = call.Arg<ISnowflakeResultSet>();
            return _reader;
        });

        var reader = _statement.ExecuteReader(PlainCtx);

        Assert.Same(_reader, reader);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        Assert.Equal([FirstChild, SecondChild, ThirdChild], passedQueryIds);
        Assert.NotNull(wrapped);
        _readerFactory.Received(1).CreateResultSet(
            Arg.Any<IRecordBatchSource>(),
            Arg.Is<ResultSetDescriptor>(descriptor => descriptor.QueryId == FirstChild),
            2,
            TimeZoneInfo.Local,
            numberOverflowAsString: false);
        _ = _driver.Received(1).ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>());
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Id == 11));
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ExecuteReaderAsyncOfAMultiStatementQueryWithoutStatementsHasNoFirstResultAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId));
        WireCreateMultiResultSet();

        var reader = await _statement.ExecuteReaderAsync(PlainCtx, CancellationToken.None).ConfigureAwait(false);

        Assert.Same(_reader, reader);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _readerFactory.Received(1).CreateMultiResultSet(ExecutedQueryId, Arg.Is<IReadOnlyList<string>>(ids => ids.Count == 0), Arg.Any<Func<string, CancellationToken, Task<ISnowflakeResultSet>>>());
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetResultSetAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheFirstStatementThatCannotBeFetchedFailsExecuteReader()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        WireCreateMultiResultSet();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(ServerError("result expired", 2003, FirstChild)));

        var exception = Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _readerFactory.DidNotReceiveWithAnyArgs().Create(default(ISnowflakeResultSet)!);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheFirstStatementErrorWithoutAQueryIdIsEnrichedWithThatQueryId()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        WireCreateMultiResultSet();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new ServiceException(new DriverException { Message = "result expired", VendorCode = 2003 })));

        var exception = Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CallerCancellationDuringFirstChildFetchFailsExecuteReaderWithQueryCancelledAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        WireCreateMultiResultSet();
        using var cancellation = new CancellationTokenSource();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(_ =>
            {
                cancellation.Cancel();
                return Task.FromException<ResultSetResponse>(new OperationCanceledException(cancellation.Token));
            });

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(
            () => _statement.ExecuteReaderAsync(PlainCtx, cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommandTimeoutDuringFirstChildFetchFailsExecuteReaderWithRequestTimeoutAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        WireCreateMultiResultSet();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(async call =>
            {
                await Task.Delay(Timeout.InfiniteTimeSpan, call.Arg<CancellationToken>()).ConfigureAwait(false);
                return new ResultSetResponse();
            });

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(
            () => _statement.ExecuteReaderAsync(PlainCtx with { CommandTimeout = TimeSpan.FromSeconds(1) }, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.REQUEST_TIMEOUT, exception.Error);
        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancellationDuringChildFetchFailsExecuteNonQueryWithChildQueryIdAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        using var cancellation = new CancellationTokenSource();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(_ =>
            {
                cancellation.Cancel();
                return Task.FromException<ResultSetResponse>(new OperationCanceledException(cancellation.Token));
            });

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(
            () => _statement.ExecuteNonQueryAsync(PlainCtx, null, cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ChildResultSetConstructionFailureDisposesTheExportedBatches()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: null);
        WireCreateMultiResultSet();
        var producer = new FakeArrowArrayStream(BatchSchema);
        UnitStreamRpcs.ServeGetStream(_driver, producer);
        var failure = new InvalidOperationException("child result set creation failed");
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(_ => throw failure);

        var exception = Assert.Throws<InvalidOperationException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Same(failure, exception);
        Assert.Equal(1, producer.DisposeCalls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReaderCreationFailureClosesTheFirstStatementResult()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: null);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        var first = Substitute.For<ISnowflakeResultSet>();
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(first);
        WireCreateMultiResultSet();
        var failure = new InvalidOperationException("reader construction failed");
        _readerFactory.Create(Arg.Any<ISnowflakeResultSet>()).Returns(_ => throw failure);

        var exception = Assert.Throws<InvalidOperationException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Same(failure, exception);
        first.Received(1).Close();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task TheReaderOpensLaterStatementsOnDemandWithTheCallersTokenAsync()
    {
        var opener = await OpenMultiReaderAsync(FirstChild, SecondChild, CancellationToken.None).ConfigureAwait(false);
        ServeChild(SecondChild, handleId: 12, rowsAffected: 4);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        var second = Substitute.For<ISnowflakeResultSet>();
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(second);
        _statementInterpreter.CalculateRecordsAffected(Arg.Any<ResultSetDescriptor>()).Returns(4);
        using var cancellation = new CancellationTokenSource();

        var child = await opener(SecondChild, cancellation.Token).ConfigureAwait(false);

        Assert.Same(second, child);
        _ = _driver.Received(1).ConnectionGetResultSetAsync(
            Arg.Is<ConnectionGetResultSetRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.QueryId == SecondChild),
            cancellation.Token);
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Id == 12));
        _readerFactory.Received(1).CreateResultSet(
            Arg.Any<IRecordBatchSource>(),
            Arg.Is<ResultSetDescriptor>(descriptor => descriptor.QueryId == SecondChild),
            4,
            TimeZoneInfo.Local,
            numberOverflowAsString: false);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AServerErrorOfALaterStatementReachesTheReaderAsACarrierWithThatQueryIdAsync()
    {
        var opener = await OpenMultiReaderAsync(FirstChild, SecondChild, CancellationToken.None).ConfigureAwait(false);
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new ServiceException(new DriverException { Message = "result expired", VendorCode = 2003 })));

        var exception = await Assert.ThrowsAsync<SnowflakeServerException>(() => opener(SecondChild, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal("result expired", exception.Message);
        Assert.Equal(SecondChild, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledFetchOfALaterStatementIsACancellationCarrierWithThatQueryIdAsync()
    {
        var opener = await OpenMultiReaderAsync(FirstChild, SecondChild, CancellationToken.None).ConfigureAwait(false);
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new OperationCanceledException()));

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(() => opener(SecondChild, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(SecondChild, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ATransportFailureOfALaterStatementIsADriverCarrierWithThatQueryIdAsync()
    {
        var opener = await OpenMultiReaderAsync(FirstChild, SecondChild, CancellationToken.None).ConfigureAwait(false);
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new TransportException("transport down")));

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => opener(SecondChild, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(SecondChild, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledServiceOrTransportErrorOfALaterStatementIsACancellationCarrierAsync()
    {
        var opener = await OpenMultiReaderAsync(FirstChild, SecondChild, CancellationToken.None).ConfigureAwait(false);
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new ServiceException(new DriverException { Kind = ErrorKind.Cancelled, Message = "cancelled" })));

        var serviceCancel = await Assert.ThrowsAsync<SnowflakeCancellationException>(() => opener(SecondChild, CancellationToken.None)).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, serviceCancel.Error);
        Assert.Equal(SecondChild, serviceCancel.QueryId);

        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(new TransportException("cancelled transport")));

        var transportCancel = await Assert.ThrowsAsync<SnowflakeCancellationException>(() => opener(SecondChild, cancellation.Token)).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, transportCancel.Error);
        Assert.Equal(SecondChild, transportCancel.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ExecuteInAsyncModeOfAMultiStatementQueryReturnsTheParentQueryIdAsync()
    {
        ServeMulti(MultiResult(ExecutedQueryId, FirstChild, SecondChild));

        var queryId = await _statement.ExecuteInAsyncModeAsync(PlainCtx, CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(ExecutedQueryId, queryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetResultSetAsync(default!, default);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task GetResultsFromQueryIdOpensAMultiStatementReaderOverTheParentQueryAsync()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(MultiResult(AsyncQueryId.Value, FirstChild, SecondChild));
        ServeChild(FirstChild, handleId: 11, rowsAffected: null);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        var first = Substitute.For<ISnowflakeResultSet>();
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(first);
        WireCreateMultiResultSet();

        var reader = await _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None).ConfigureAwait(false);

        Assert.Same(_reader, reader);
        Assert.Equal(AsyncQueryId.Value, _statement.LastQueryId);
        _readerFactory.Received(1).CreateMultiResultSet(
            AsyncQueryId.Value,
            Arg.Is<IReadOnlyList<string>>(ids => ids.SequenceEqual(new[] { FirstChild, SecondChild })),
            Arg.Any<Func<string, CancellationToken, Task<ISnowflakeResultSet>>>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFirstStatementThatCannotBeFetchedFailsGetResultsFromQueryIdWithItsQueryIdAsync()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(MultiResult(AsyncQueryId.Value, FirstChild));
        WireCreateMultiResultSet();
        _driver.ConnectionGetResultSetAsync(Arg.Any<ConnectionGetResultSetRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetResponse>(ServerError("result expired", 2003, FirstChild)));

        var exception = await Assert.ThrowsAsync<SnowflakeServerException>(
            () => _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(FirstChild, exception.QueryId);
        Assert.Equal(AsyncQueryId.Value, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReaderThatCannotOpenItsStreamReleasesTheResultSet()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));
        _driver.ResultSetExportStreamAsync(Arg.Any<ResultSetExportStreamRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetExportStreamResponse>(new ServiceException(new DriverException { Message = "stream unavailable" })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        Received.InOrder(() =>
        {
            _driver.ResultSetExportStreamAsync(Arg.Is<ResultSetExportStreamRequest>(request => request.ResultSetHandle.Equals(ResultHandle)), Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
            _driver.StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StreamIsReleasedWhenTheExportCallFailsAfterFillingIt()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));
        var producer = new FakeArrowArrayStream(BatchSchema);
        _driver.ResultSetExportStreamAsync(Arg.Any<ResultSetExportStreamRequest>(), Arg.Any<CancellationToken>())
            .Returns(call =>
            {
                ArrowStreamExporter.ExportStreamInto(producer, call.Arg<ResultSetExportStreamRequest>().OutStream.Value.Span);
                return Task.FromException<ResultSetExportStreamResponse>(new ServiceException(new DriverException { Message = "export failed" }));
            });

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(1, producer.DisposeCalls);
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
        _readerFactory.DidNotReceiveWithAnyArgs().Create(default!, default!, default, default!, default);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void ExecuteReaderPassesTheConnectionsNumberOverflowSettingToTheReaderFactory(bool numberOverflowAsString)
    {
        _connection.NumberOverflowAsString.Returns(numberOverflowAsString);
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId, rowsAffected: 3));
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema, UnitBatches.Batch(UnitBatches.Int64(42))));

        _statement.ExecuteReader(PlainCtx);

        _readerFactory.Received(1).Create(
            Arg.Any<IRecordBatchSource>(),
            Arg.Any<ResultSetDescriptor>(),
            Arg.Any<int>(),
            Arg.Any<TimeZoneInfo>(),
            numberOverflowAsString);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteReaderReleasesTheResultSetOnceItsStreamIsOpenAndHandsTheStreamToTheReader()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId, rowsAffected: 3));
        var producer = new FakeArrowArrayStream(BatchSchema, UnitBatches.Batch(UnitBatches.Int64(42)));
        UnitStreamRpcs.ServeGetStream(_driver, producer);
        _statementInterpreter.CalculateRecordsAffected(Arg.Is<ResultSetDescriptor>(descriptor => descriptor.RowsAffected == 3)).Returns(3);
        IRecordBatchSource? handedOver = null;
        _readerFactory.Create(Arg.Do<IRecordBatchSource>(source => handedOver = source), Arg.Any<ResultSetDescriptor>(), Arg.Any<int>(), Arg.Any<TimeZoneInfo>(), Arg.Any<bool>());

        var reader = _statement.ExecuteReader(PlainCtx);

        Assert.Same(_reader, reader);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _readerFactory.Received(1).Create(
            Arg.Any<IRecordBatchSource>(),
            Arg.Is<ResultSetDescriptor>(descriptor => descriptor.QueryId == ExecutedQueryId),
            3,
            TimeZoneInfo.Local,
            numberOverflowAsString: false);
        _readerFactory.DidNotReceiveWithAnyArgs().CreateForSchemaOnly(default!);
        Received.InOrder(() =>
        {
            _driver.ResultSetExportStreamAsync(
                Arg.Is<ResultSetExportStreamRequest>(request => request.ResultSetHandle.Equals(ResultHandle) && request.OutStream.Value.Length == sizeof(long)),
                Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
            _driver.StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
        });
        Assert.Equal(0, producer.DisposeCalls);

        using (var batch = handedOver!.Next())
            Assert.Equal(42L, Assert.IsType<Apache.Arrow.Int64Array>(batch!.Column(0)).GetValue(0));
        handedOver.Dispose();
        Assert.Equal(1, producer.DisposeCalls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReaderCreationFailureReleasesTheResultSet()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));
        var producer = new FakeArrowArrayStream(BatchSchema);
        UnitStreamRpcs.ServeGetStream(_driver, producer);
        var failure = new InvalidOperationException("reader construction failed");
        _readerFactory.Create(default!, default!, default, default!, default).ReturnsForAnyArgs(_ => throw failure);

        var exception = Assert.Throws<InvalidOperationException>(() => _statement.ExecuteReader(PlainCtx));

        Assert.Same(failure, exception);
        Received.InOrder(() =>
        {
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
            _driver.StatementRelease(Arg.Is<StatementReleaseRequest>(request => request.StmtHandle.Equals(StmtHandle)));
        });
        Assert.Equal(1, producer.DisposeCalls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DescribeOnlyPreparesInsteadOfExecuting()
    {
        _driver.StatementPrepareAsync(Arg.Any<StatementPrepareRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<StatementPrepareResponse>(new ServiceException(new DriverException { Message = "cannot describe" })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(PlainCtx with { DescribeOnly = true }));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        _ = _driver.Received(1).StatementPrepareAsync(Arg.Is<StatementPrepareRequest>(request => request.StmtHandle.Equals(StmtHandle)), Arg.Any<CancellationToken>());
        _ = _driver.DidNotReceiveWithAnyArgs().StatementExecuteQueryAsync(default!, default);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DescribeOnlyReturnsASchemaOnlyReaderWithThePreparedColumns()
    {
        var prepared = new PrepareResult { QueryId = ExecutedQueryId, Stream = UnitArrowStreams.Int64Column(), SqlState = "02000" };
        prepared.Columns.Add(new ColumnMetadata { Name = "C1", Type = "FIXED" });
        _driver.StatementPrepareAsync(Arg.Any<StatementPrepareRequest>(), Arg.Any<CancellationToken>())
            .Returns(new StatementPrepareResponse { Result = prepared });

        var reader = _statement.ExecuteReader(PlainCtx with { DescribeOnly = true });

        Assert.Same(_reader, reader);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _readerFactory.Received(1).CreateForSchemaOnly(
            Arg.Is<ResultSetDescriptor>(descriptor =>
                descriptor.QueryId == ExecutedQueryId
                && descriptor.SqlState == "02000"
                && descriptor.Columns.Count == 1
                && descriptor.Columns[0].Name == "C1"
                && descriptor.Columns[0].Type == "FIXED"));
        _readerFactory.DidNotReceiveWithAnyArgs().Create(default!, default!, default, default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().StatementExecuteQueryAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutionWithoutBindingsSendsNone()
    {
        StatementExecuteQueryRequest? sent = null;
        _driver.StatementExecuteQueryAsync(Arg.Do<StatementExecuteQueryRequest>(request => sent = request), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId));

        _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.NotNull(sent);
        Assert.Null(sent.Bindings);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task EveryExecutionModeSendsTheBindingsReadableDuringTheCallAsync()
    {
        var seen = new List<byte[]>();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call =>
        {
            seen.Add(ReadBindings(call.Arg<StatementExecuteQueryRequest>().Bindings));
            return Task.FromResult(SingleResult(ExecutedQueryId));
        });
        _driver.ResultSetExportStreamAsync(Arg.Any<ResultSetExportStreamRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetExportStreamResponse>(new ServiceException(new DriverException { Message = "no stream" })));
        var ctx = PlainCtx with { Bindings = ScalarBindings };

        _statement.ExecuteNonQuery(ctx, null);
        await _statement.ExecuteNonQueryAsync(ctx, null, CancellationToken.None).ConfigureAwait(false);
        _statement.ExecuteInAsyncMode(ctx);
        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(ctx));

        Assert.Equal(4, seen.Count);
        Assert.All(seen, bindings => Assert.Equal(BindingsJson, bindings));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayBindingsBelowTheThresholdAreSentWithTheQuery()
    {
        StageBindingThresholdIs(5);
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = TwoRowsOfTwoParameters }, null);

        var (encoding, bytes) = Assert.Single(sent);
        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, encoding);
        Assert.Equal(TwoRowsOfTwoParametersJson, bytes);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ArrayBindingsReachingTheThresholdAreUploadedToTheStageInEveryExecutionModeAsync()
    {
        StageBindingThresholdIs(4);
        var sent = RecordSentBindings();
        _driver.ResultSetExportStreamAsync(Arg.Any<ResultSetExportStreamRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetExportStreamResponse>(new ServiceException(new DriverException { Message = "no stream" })));
        var ctx = PlainCtx with { Bindings = TwoRowsOfTwoParameters };

        _statement.ExecuteNonQuery(ctx, null);
        await _statement.ExecuteNonQueryAsync(ctx, null, CancellationToken.None).ConfigureAwait(false);
        _statement.ExecuteInAsyncMode(ctx);
        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(ctx));

        Assert.Equal(4, sent.Count);
        Assert.All(sent, binding =>
        {
            Assert.Equal(QueryBindings.BindingTypeOneofCase.Csv, binding.Encoding);
            Assert.Equal(TwoRowsOfTwoParametersCsv, binding.Bytes);
        });
        _ = _driver.Received(4).ConnectionGetParameterAsync(
            Arg.Is<ConnectionGetParameterRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.Key == "CLIENT_STAGE_ARRAY_BINDING_THRESHOLD"),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroThresholdSendsArrayBindingsWithTheQuery()
    {
        StageBindingThresholdIs(0);
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = TwoRowsOfTwoParameters }, null);

        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, Assert.Single(sent).Encoding);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("4", true)]
    [InlineData("5", false)]
    [InlineData("0", false)]
    [InlineData("-1", false)]
    public void ThresholdGivenAsTextIsParsed(string threshold, bool staged)
    {
        StageBindingThresholdSettingIs(new ConfigSetting { StringValue = threshold });
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = TwoRowsOfTwoParameters }, null);

        Assert.Equal(staged ? QueryBindings.BindingTypeOneofCase.Csv : QueryBindings.BindingTypeOneofCase.Json, Assert.Single(sent).Encoding);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, 32640, true)]
    [InlineData(null, 32639, false)]
    [InlineData("abc", 32640, true)]
    [InlineData("abc", 32639, false)]
    public void MissingOrUnparsableThresholdStagesFrom65280Cells(string? threshold, int rows, bool staged)
    {
        StageBindingThresholdSettingIs(threshold is null ? null : new ConfigSetting { StringValue = threshold });
        var sent = RecordSentBindings();
        var bindings = Bindings(
            new SnowflakeDbParameter { ParameterName = "1", DbType = DbType.Int32, Value = new int[rows] },
            new SnowflakeDbParameter { ParameterName = "2", DbType = DbType.Int32, Value = new int[rows] });

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = bindings }, null);

        Assert.Equal(staged ? QueryBindings.BindingTypeOneofCase.Csv : QueryBindings.BindingTypeOneofCase.Json, Assert.Single(sent).Encoding);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StageBindingFailureSendsTheBindingsWithTheQueryInstead()
    {
        StageBindingThresholdIs(1);
        var sent = RecordSentBindings(StageBindingFailure());

        var count = _statement.ExecuteNonQuery(PlainCtx with { Bindings = TwoRowsOfTwoParameters }, null);

        Assert.Equal(0, count);
        Assert.Equal(2, sent.Count);
        Assert.Equal(QueryBindings.BindingTypeOneofCase.Csv, sent[0].Encoding);
        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, sent[1].Encoding);
        Assert.Equal(TwoRowsOfTwoParametersJson, sent[1].Bytes);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampLtzArrayBindingsAreStagedInTheSessionTimeZone()
    {
        StageBindingThresholdIs(1);
        SessionTimeZoneIs("America/Los_Angeles");
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = TimestampLtzRows }, null);

        var (encoding, bytes) = Assert.Single(sent);
        Assert.Equal(QueryBindings.BindingTypeOneofCase.Csv, encoding);
        Assert.Equal("\"2024-02-29 03:45:30.0000000 -08:00\"\n\"2024-07-01 05:00:00.0000000 -07:00\"\n", Encoding.UTF8.GetString(bytes));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnresolvableSessionTimeZoneSendsTimestampLtzBindingsWithTheQuery()
    {
        StageBindingThresholdIs(1);
        SessionTimeZoneIs("Not/A_Zone");
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = TimestampLtzRows }, null);

        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, Assert.Single(sent).Encoding);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OtherFailureOfAStagedExecutionIsNotRetried()
    {
        StageBindingThresholdIs(1);
        var sent = RecordSentBindings(new ServiceException(new DriverException { Message = "insert failed" }));

        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx with { Bindings = TwoRowsOfTwoParameters }, null));

        Assert.Equal(QueryBindings.BindingTypeOneofCase.Csv, Assert.Single(sent).Encoding);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScalarBindingsDoNotReadTheThreshold()
    {
        var sent = RecordSentBindings();

        _statement.ExecuteNonQuery(PlainCtx with { Bindings = ScalarBindings }, null);

        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, Assert.Single(sent).Encoding);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetParameterAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DescribeOnlySendsArrayBindingsToPrepareWithoutTheStage()
    {
        StageBindingThresholdIs(1);
        byte[]? seen = null;
        _driver.StatementPrepareAsync(Arg.Any<StatementPrepareRequest>(), Arg.Any<CancellationToken>()).Returns(call =>
        {
            seen = ReadBindings(call.Arg<StatementPrepareRequest>().Bindings);
            return Task.FromException<StatementPrepareResponse>(new ServiceException(new DriverException { Message = "cannot describe" }));
        });

        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(PlainCtx with { DescribeOnly = true, Bindings = TwoRowsOfTwoParameters }));

        Assert.Equal(TwoRowsOfTwoParametersJson, seen);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetParameterAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DescribeOnlySendsTheBindingsToPrepare()
    {
        byte[]? seen = null;
        _driver.StatementPrepareAsync(Arg.Any<StatementPrepareRequest>(), Arg.Any<CancellationToken>()).Returns(call =>
        {
            seen = ReadBindings(call.Arg<StatementPrepareRequest>().Bindings);
            return Task.FromException<StatementPrepareResponse>(new ServiceException(new DriverException { Message = "cannot describe" }));
        });

        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteReader(PlainCtx with { DescribeOnly = true, Bindings = ScalarBindings }));

        Assert.Equal(BindingsJson, seen);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelledExecutionKeepsTheBindingsUntilTheNativeCallCompletesAsync()
    {
        var executing = Signal();
        var nativeCall = new TaskCompletionSource<ExecuteQueryResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        StatementExecuteQueryRequest? sent = null;
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call =>
        {
            sent = call.Arg<StatementExecuteQueryRequest>();
            executing.TrySetResult(true);
            return nativeCall.Task;
        });
        using var caller = new CancellationTokenSource();
        var running = _statement.ExecuteNonQueryAsync(PlainCtx with { Bindings = ScalarBindings }, null, caller.Token);
        await executing.Task.ConfigureAwait(false);

        caller.Cancel();
        await Task.Delay(50, TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.False(running.IsCompleted);
        Assert.Equal(BindingsJson, ReadBindings(sent!.Bindings));

        nativeCall.SetCanceled();
        await Assert.ThrowsAsync<SnowflakeCancellationException>(() => running).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelStopsRunningExecutionAndReleasesTheStatementAsync()
    {
        var executing = Signal();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call => HangAsync<ExecuteQueryResponse>(executing, call.ArgAt<CancellationToken>(1)));
        var running = _statement.ExecuteNonQueryAsync(PlainCtx, null, CancellationToken.None);
        await executing.Task.ConfigureAwait(false);

        _statement.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CallerTokenCancellationIsReportedAsQueryCancelledAsync()
    {
        var executing = Signal();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call => HangAsync<ExecuteQueryResponse>(executing, call.ArgAt<CancellationToken>(1)));
        using var caller = new CancellationTokenSource();
        var running = _statement.ExecuteNonQueryAsync(PlainCtx, null, caller.Token);
        await executing.Task.ConfigureAwait(false);

        caller.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(() => running).ConfigureAwait(false);
        Assert.Equal(nameof(SFError.QUERY_CANCELLED), exception.Message);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AsyncCommandTimeoutIsReportedAsRequestTimeoutAsync()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call => HangAsync<ExecuteQueryResponse>(Signal(), call.ArgAt<CancellationToken>(1)));

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(
            () => _statement.ExecuteNonQueryAsync(PlainCtx with { CommandTimeout = TimeSpan.FromSeconds(1) }, null, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(nameof(SFError.REQUEST_TIMEOUT), exception.Message);
        Assert.Equal([1], exception.Args);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SyncCommandTimeoutIsReportedAsQueryCancelled()
    {
        Skip.OnOldDriver("BD#cancel-missing-running-query-throws-query-cancelled", "pins the new driver's behavior");
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call => HangAsync<ExecuteQueryResponse>(Signal(), call.ArgAt<CancellationToken>(1)));

        var exception = Assert.Throws<SnowflakeDriverException>(
            () => _statement.ExecuteNonQuery(PlainCtx with { CommandTimeout = TimeSpan.FromSeconds(1) }, null));

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task SecondOperationWhileOneIsInFlightIsRejectedAsync()
    {
        var waiting = PollerWaitsUntilCancelled();
        var running = _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None);
        await waiting.Task.ConfigureAwait(false);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.STATEMENT_ALREADY_RUNNING_QUERY, exception.Error);
        _ = _driver.DidNotReceiveWithAnyArgs().StatementNewAsync(default!, default);
        _statement.Cancel();
        await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task StatusLookupDoesNotNeedTheInFlightSlotAsync()
    {
        var waiting = PollerWaitsUntilCancelled();
        _poller.FetchStatusAsync(default!, default, default).ReturnsForAnyArgs(QueryStatus.Running);
        var running = _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None);
        await waiting.Task.ConfigureAwait(false);

        var status = _statement.GetQueryStatus(AsyncQueryId);

        Assert.Equal(QueryStatus.Running, status);
        _statement.Cancel();
        await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailedExecutionFreesTheStatementForTheNextOne()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(
            Task.FromException<ExecuteQueryResponse>(ServerError("warehouse suspended", 606, FailedQueryId)),
            Task.FromResult(SingleResult(ExecutedQueryId, rowsAffected: 2)));
        _statementInterpreter.CalculateUpdateCount(Arg.Is<ResultSetDescriptor>(descriptor => descriptor.RowsAffected == 2)).Returns(2);
        Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        var count = _statement.ExecuteNonQuery(PlainCtx, null);

        Assert.Equal(2, count);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task GetQueryStatusAsksThePollerWithTheConnectionHandleAsync()
    {
        _poller.FetchStatusAsync(default!, default, default).ReturnsForAnyArgs(QueryStatus.Queued);

        var status = await _statement.GetQueryStatusAsync(AsyncQueryId, CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(QueryStatus.Queued, status);
        _ = _poller.Received(1).FetchStatusAsync(ConnHandle, AsyncQueryId, Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailedStatusLookupIsMappedWithoutChangingTheLastQueryId()
    {
        _poller.FetchStatusAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException<QueryStatus>(
            new ServiceException(new DriverException { Message = "lookup failed", QueryId = FailedQueryId })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetQueryStatus(AsyncQueryId));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(FailedQueryId, exception.QueryId);
        Assert.Null(_statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ResultFetchAfterTheWaitSendsTheQueryIdAndMapsAServerErrorAsync()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(ServerError("result expired", 2003, FailedQueryId)));

        var exception = await Assert.ThrowsAsync<SnowflakeServerException>(
            () => _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal("result expired", exception.Message);
        Assert.Equal(FailedQueryId, _statement.LastQueryId);
        _ = _poller.Received(1).WaitUntilFinishedAsync(Arg.Any<Func<ConnectionHandle>>(), AsyncQueryId, Arg.Any<CancellationToken>());
        _ = _driver.Received(1).ConnectionGetQueryResultAsync(
            Arg.Is<ConnectionGetQueryResultRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.QueryId == AsyncQueryId.Value),
            Arg.Any<CancellationToken>());
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionAbortQueryAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task GetResultsFromQueryIdOpensAReaderOnceTheWaitEndsAsync()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(SingleResult(AsyncQueryId.Value, rowsAffected: 7));
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        _statementInterpreter.CalculateRecordsAffected(Arg.Is<ResultSetDescriptor>(descriptor => descriptor.RowsAffected == 7)).Returns(7);

        var reader = await _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None).ConfigureAwait(false);

        Assert.Same(_reader, reader);
        Assert.Equal(AsyncQueryId.Value, _statement.LastQueryId);
        Received.InOrder(() =>
        {
            _poller.WaitUntilFinishedAsync(Arg.Any<Func<ConnectionHandle>>(), AsyncQueryId, Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
            _readerFactory.Create(
                Arg.Any<IRecordBatchSource>(),
                Arg.Is<ResultSetDescriptor>(descriptor => descriptor.QueryId == AsyncQueryId.Value),
                7,
                TimeZoneInfo.Local,
                numberOverflowAsString: false);
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelDuringTheWaitStopsWaitingWithoutAbortingTheQueryAsync()
    {
        var waiting = PollerWaitsUntilCancelled();
        var running = _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None);
        await waiting.Task.ConfigureAwait(false);

        _statement.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionAbortQueryAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CallerTokenCancellationDuringTheWaitStopsWaitingWithoutAbortingTheQueryAsync()
    {
        var waiting = PollerWaitsUntilCancelled();
        using var caller = new CancellationTokenSource();
        var running = _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, caller.Token);
        await waiting.Task.ConfigureAwait(false);

        caller.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(() => running).ConfigureAwait(false);
        Assert.Equal(nameof(SFError.QUERY_CANCELLED), exception.Message);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionAbortQueryAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task DisposeCancelsTheWaitAndLeavesTheStatementUsableAsync()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(SingleResult(ExecutedQueryId, rowsAffected: 1));
        _statementInterpreter.CalculateUpdateCount(Arg.Is<ResultSetDescriptor>(descriptor => descriptor.RowsAffected == 1)).Returns(1);
        var waiting = PollerWaitsUntilCancelled();
        var running = _statement.GetResultsFromQueryIdAsync(AsyncQueryId, null, CancellationToken.None);
        await waiting.Task.ConfigureAwait(false);

        _statement.Dispose();

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(1, _statement.ExecuteNonQuery(PlainCtx, null));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SyncCommandTimeoutStopsTheWaitWithoutAbortingTheQuery()
    {
        PollerWaitsUntilCancelled();

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, TimeSpan.FromSeconds(1)));

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionAbortQueryAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AsyncCommandTimeoutStopsTheWaitAsRequestTimeoutAsync()
    {
        PollerWaitsUntilCancelled();

        var exception = await Assert.ThrowsAsync<SnowflakeCancellationException>(
            () => _statement.GetResultsFromQueryIdAsync(AsyncQueryId, TimeSpan.FromSeconds(1), CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.REQUEST_TIMEOUT, exception.Error);
        Assert.Equal([1], exception.Args);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionAbortQueryAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommandTimeoutDoesNotCutShortAWaitThatFinishesInTime()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(ServerError("result expired", 2003, FailedQueryId)));

        Assert.Throws<SnowflakeServerException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, TimeSpan.FromMinutes(5)));

        _ = _driver.Received(1).ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)CancellationAbortOutcome.Aborted)]
    [InlineData((int)CancellationAbortOutcome.NotRunning)]
    public void CoreCancellationDoesNotCarryTheCoreErrorDetails(int outcome)
    {
        var error = UniversalCoreErrorDetails.Error();
        error.Kind = ErrorKind.Cancelled;
        error.CancellationAbortOutcome = (CancellationAbortOutcome)outcome;
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(new ServiceException(error)));

        var exception = Assert.ThrowsAny<SnowflakeException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Null(exception.InnerException);
        Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, exception.ToString());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WaitFailureIsMappedWithoutFetchingTheResult()
    {
        _poller.WaitUntilFinishedAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException(
            new ServiceException(new DriverException { Message = "lookup failed", QueryId = FailedQueryId })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, null));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Null(_statement.LastQueryId);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverErrorFromTheWaitReachesTheCallerUnchanged()
    {
        var noData = new SnowflakeDriverException(SFError.QUERY_RESULT_NO_DATA_RETRIES_EXCEEDED, AsyncQueryId.Value);
        _poller.WaitUntilFinishedAsync(default!, default, default).ReturnsForAnyArgs(Task.FromException(noData));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, null));

        Assert.Same(noData, exception);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CancelWithNothingInFlightDoesNothing()
    {

        _statement.Cancel();

        Assert.Empty(_driver.ReceivedCalls());
        Assert.Null(_statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ServerErrorWhileSubmittingInAsyncModeIsMappedAsync()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(ServerError("SQL compilation error", 1003, FailedQueryId)));

        var exception = await Assert.ThrowsAsync<SnowflakeServerException>(
            () => _statement.ExecuteInAsyncModeAsync(PlainCtx, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(1003, exception.VendorCode);
        Assert.Equal(FailedQueryId, _statement.LastQueryId);
        _driver.ReceivedWithAnyArgs(1).StatementRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResultFetchThatCannotOpenItsStreamRecordsTheResultQueryIdAndTheRequestedOne()
    {
        _driver.ConnectionGetQueryResultAsync(Arg.Any<ConnectionGetQueryResultRequest>(), Arg.Any<CancellationToken>())
            .Returns(SingleResult(ExecutedQueryId));
        _driver.ResultSetExportStreamAsync(Arg.Any<ResultSetExportStreamRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ResultSetExportStreamResponse>(new ServiceException(new DriverException { Message = "stream unavailable" })));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, null));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        _driver.Received(1).ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionClosedBeforeTheResultFetchCarriesTheRequestedQueryId()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.GetResultsFromQueryId(AsyncQueryId, null));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, exception.Error);
        Assert.Equal(AsyncQueryId.Value, exception.QueryId);
        Assert.Contains("GetConnectionHandle", exception.StackTrace);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetQueryResultAsync(default!, default);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)CancellationAbortOutcome.Aborted)]
    [InlineData((int)CancellationAbortOutcome.NotConfirmed)]
    public void CoreCancellationThatReachedARunningQueryIsReportedAsTheServerCancellation(int outcome)
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(CoreCancellation(FailedQueryId, (CancellationAbortOutcome?)outcome)));

        var exception = Assert.Throws<SnowflakeServerException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal("57014", exception.SqlState);
        Assert.Equal(604, exception.VendorCode);
        Assert.Equal("SQL execution canceled", exception.Message);
        Assert.Equal(FailedQueryId, exception.QueryId);
        Assert.Equal(FailedQueryId, _statement.LastQueryId);
        Assert.Null(exception.InnerException);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)CancellationAbortOutcome.NotRunning)]
    [InlineData(null)]
    public void CoreCancellationThatDidNotReachARunningQueryIsReportedAsQueryCancelled(int? outcome)
    {
        Skip.OnOldDriver("BD#cancel-missing-running-query-throws-query-cancelled", "pins the new driver's behavior");
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(CoreCancellation(FailedQueryId, (CancellationAbortOutcome?)outcome)));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.Equal(FailedQueryId, exception.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CoreCancellationWithoutAQueryIdLeavesItUnset()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(CoreCancellation(null, null)));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Null(exception.QueryId);
        Assert.Null(_statement.LastQueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task TransportFailureAfterCancelIsReportedAsQueryCancelledAsync()
    {
        var executing = Signal();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(call => TransportFailureOnCancellationAsync<ExecuteQueryResponse>(executing, call.ArgAt<CancellationToken>(1)));
        var running = _statement.ExecuteNonQueryAsync(PlainCtx, null, CancellationToken.None);
        await executing.Task.ConfigureAwait(false);

        _statement.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
        Assert.IsType<TransportException>(exception.InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransportFailureWithoutCancellationIsAnInternalError()
    {
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ExecuteQueryResponse>(new TransportException("transport down")));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecuteNonQuery(PlainCtx, null));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.IsType<TransportException>(exception.InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelOfAnAsyncExecutionWithATimeoutIsNotReportedAsATimeoutAsync()
    {
        var executing = Signal();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(call => HangAsync<ExecuteQueryResponse>(executing, call.ArgAt<CancellationToken>(1)));
        var running = _statement.ExecuteNonQueryAsync(PlainCtx with { CommandTimeout = TimeSpan.FromMinutes(5) }, null, CancellationToken.None);
        await executing.Task.ConfigureAwait(false);

        _statement.Cancel();

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => running).ConfigureAwait(false);
        Assert.Equal(SFError.QUERY_CANCELLED, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelEndsTheRunningExecutionPromptlyAsync()
    {
        var executing = Signal();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>())
            .Returns(call => HangAsync<ExecuteQueryResponse>(executing, call.ArgAt<CancellationToken>(1)));
        var running = _statement.ExecuteNonQueryAsync(PlainCtx, null, CancellationToken.None);
        await executing.Task.ConfigureAwait(false);

        _statement.Cancel();

        var finished = await Task.WhenAny(running, Task.Delay(TimeSpan.FromSeconds(10), CancellationToken.None)).ConfigureAwait(false);
        Assert.Same(running, finished);
        Assert.True(running.IsFaulted);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecuteReaderReadsTimestampLtzInTheSessionTimeZoneWhenTheConnectionHonorsIt()
    {
        _connection.HonorSessionTimezone.Returns(true);
        ServeResultWithColumns(UnitBatches.FixedColumn(), UnitBatches.TimestampLtzColumn("C2"));
        _driver.ConnectionGetParameterAsync(Arg.Any<ConnectionGetParameterRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = new ConfigSetting { StringValue = "UTC" } });

        _statement.ExecuteReader(PlainCtx);

        _ = _driver.Received(1).ConnectionGetParameterAsync(
            Arg.Is<ConnectionGetParameterRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.Key == "TIMEZONE"),
            Arg.Any<CancellationToken>());
        _readerFactory.Received(1).Create(
            Arg.Any<IRecordBatchSource>(),
            Arg.Any<ResultSetDescriptor>(),
            Arg.Any<int>(),
            Arg.Is<TimeZoneInfo>(timeZone => timeZone.BaseUtcOffset == TimeSpan.Zero && !timeZone.SupportsDaylightSavingTime),
            numberOverflowAsString: false);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    public void ExecuteReaderReadsTheLocalTimeZoneWithoutAskingForTheSessionOne(bool honorSessionTimezone, bool hasTimestampLtz)
    {
        _connection.HonorSessionTimezone.Returns(honorSessionTimezone);
        var second = hasTimestampLtz ? UnitBatches.TimestampLtzColumn("C2") : UnitBatches.TimestampTzColumn("C2");
        ServeResultWithColumns(UnitBatches.FixedColumn(), second);

        _statement.ExecuteReader(PlainCtx);

        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionGetParameterAsync(default!, default);
        _readerFactory.Received(1).Create(
            Arg.Any<IRecordBatchSource>(), Arg.Any<ResultSetDescriptor>(), Arg.Any<int>(), TimeZoneInfo.Local, numberOverflowAsString: false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamSendsTheBytesInBoundedChunksAndOpensTheReaderOverThePutResult()
    {
        var payload = new byte[UploadChunkSize + 10];
        new Random(1).NextBytes(payload);
        var chunks = new List<byte[]>();
        ServeUpload(chunks);
        var producer = new FakeArrowArrayStream(BatchSchema, UnitBatches.Batch(UnitBatches.Int64(1)));
        UnitStreamRpcs.ServeGetStream(_driver, producer);
        _statementInterpreter.CalculateRecordsAffected(Arg.Any<ResultSetDescriptor>()).Returns(1);

        var reader = _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream(payload));

        Assert.Same(_reader, reader);
        Assert.Equal(ExecutedQueryId, _statement.LastQueryId);
        Assert.Equal([UploadChunkSize, 10], chunks.Select(chunk => chunk.Length));
        Assert.Equal(payload, chunks.SelectMany(chunk => chunk));
        Received.InOrder(() =>
        {
            _driver.ConnectionUploadStreamBeginAsync(Arg.Is<ConnectionUploadStreamBeginRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.Sql == PutSql), Arg.Any<CancellationToken>());
            _driver.ConnectionUploadStreamChunkAsync(Arg.Any<ConnectionUploadStreamChunkRequest>(), Arg.Any<CancellationToken>());
            _driver.ConnectionUploadStreamChunkAsync(Arg.Any<ConnectionUploadStreamChunkRequest>(), Arg.Any<CancellationToken>());
            _driver.ConnectionUploadStreamFinishAsync(Arg.Is<ConnectionUploadStreamFinishRequest>(request => request.UploadHandle.Equals(UploadHandle)), Arg.Any<CancellationToken>());
            _driver.ResultSetExportStreamAsync(Arg.Is<ResultSetExportStreamRequest>(request => request.ResultSetHandle.Equals(ResultHandle)), Arg.Any<CancellationToken>());
            _driver.ResultSetRelease(Arg.Is<ResultSetReleaseRequest>(request => request.ResultSetHandle.Equals(ResultHandle)));
        });
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamAbortAsync(default!, default);
        _driver.DidNotReceiveWithAnyArgs().StatementNewAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamSendsTheQueryTagWithTheBeginRequest()
    {
        ServeUpload([]);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));

        _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, "nightly-load", null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1]));

        _ = _driver.Received(1).ConnectionUploadStreamBeginAsync(
            Arg.Is<ConnectionUploadStreamBeginRequest>(request => request.HasQueryTag && request.QueryTag == "nightly-load"),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamRejectsParameterBindingsBeforeTouchingTheStream()
    {
        using var stream = new MemoryStream([1, 2, 3]);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ScalarBindings), stream));

        Assert.Equal(SFError.PUT_FROM_MEMORY_BINDINGS_NOT_SUPPORTED, exception.Error);
        Assert.Equal(0, stream.Position);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamBeginAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamLeavesTheQueryTagUnsetWhenTheCommandHasNone()
    {
        ServeUpload([]);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));

        _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1]));

        _ = _driver.Received(1).ConnectionUploadStreamBeginAsync(
            Arg.Is<ConnectionUploadStreamBeginRequest>(request => !request.HasQueryTag),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamOfAnEmptyStreamSendsNoChunksAndStillFinishes()
    {
        var chunks = new List<byte[]>();
        ServeUpload(chunks);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));

        _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream());

        Assert.Empty(chunks);
        _ = _driver.Received(1).ConnectionUploadStreamFinishAsync(Arg.Any<ConnectionUploadStreamFinishRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamAbortsTheUploadAndMapsTheErrorWhenFinishFails()
    {
        ServeUpload([]);
        _driver.ConnectionUploadStreamFinishAsync(Arg.Any<ConnectionUploadStreamFinishRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUploadStreamFinishResponse>(ServerError("SQL compilation error", 1003, FailedQueryId)));

        var exception = Assert.Throws<SnowflakeServerException>(
            () => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1, 2, 3])));

        Assert.Equal(FailedQueryId, exception.QueryId);
        Assert.Equal(FailedQueryId, _statement.LastQueryId);
        _ = _driver.Received(1).ConnectionUploadStreamAbortAsync(Arg.Is<ConnectionUploadStreamAbortRequest>(request => request.UploadHandle.Equals(UploadHandle)), Arg.Any<CancellationToken>());
        _driver.DidNotReceiveWithAnyArgs().ResultSetRelease(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamAbortsTheUploadWhenAChunkFails()
    {
        ServeUpload([]);
        _driver.ConnectionUploadStreamChunkAsync(Arg.Any<ConnectionUploadStreamChunkRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUploadStreamChunkResponse>(new ServiceException(new DriverException { Message = "chunk rejected" })));

        Assert.Throws<SnowflakeDriverException>(
            () => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1, 2, 3])));

        _ = _driver.Received(1).ConnectionUploadStreamAbortAsync(Arg.Is<ConnectionUploadStreamAbortRequest>(request => request.UploadHandle.Equals(UploadHandle)), Arg.Any<CancellationToken>());
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamFinishAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamReportsTheOriginalErrorWhenTheAbortAlsoFails()
    {
        ServeUpload([]);
        _driver.ConnectionUploadStreamFinishAsync(Arg.Any<ConnectionUploadStreamFinishRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUploadStreamFinishResponse>(ServerError("SQL compilation error", 1003, FailedQueryId)));
        _driver.ConnectionUploadStreamAbortAsync(Arg.Any<ConnectionUploadStreamAbortRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUploadStreamAbortResponse>(new ServiceException(new DriverException { Message = "unknown upload" })));

        var exception = Assert.Throws<SnowflakeServerException>(
            () => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1])));

        Assert.Equal("SQL compilation error", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamRejectedByBeginReadsNoBytesAndAbortsNothing()
    {
        _driver.ConnectionUploadStreamBeginAsync(Arg.Any<ConnectionUploadStreamBeginRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUploadStreamBeginResponse>(new ServiceException(new DriverException { Message = "requires PUT" })));
        var stream = new MemoryStream([1, 2, 3]);

        Assert.Throws<SnowflakeDriverException>(() => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(Sql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), stream));

        Assert.Equal(0, stream.Position);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamChunkAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamAbortAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExecutePutFromStreamOnAConnectionThatIsNotOpenFailsWithoutCallingCore()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(
            () => _statement.ExecutePutFromStream(new SnowflakeStatementCtx(PutSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None), new MemoryStream([1])));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, exception.Error);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionUploadStreamBeginAsync(default!, default);
    }

    private void ServeResultWithColumns(params ColumnMetadata[] columns)
    {
        var response = SingleResult(ExecutedQueryId);
        response.Single.ResultDescriptor.Columns.Add(columns);
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(response);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
    }

    private void ServeUpload(List<byte[]> receivedChunks)
    {
        _driver.ConnectionUploadStreamBeginAsync(Arg.Any<ConnectionUploadStreamBeginRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionUploadStreamBeginResponse { UploadHandle = UploadHandle });
        _driver.ConnectionUploadStreamChunkAsync(Arg.Any<ConnectionUploadStreamChunkRequest>(), Arg.Any<CancellationToken>())
            .Returns(call =>
            {
                receivedChunks.Add(call.Arg<ConnectionUploadStreamChunkRequest>().Data.ToByteArray());
                return new ConnectionUploadStreamChunkResponse();
            });
        _driver.ConnectionUploadStreamFinishAsync(Arg.Any<ConnectionUploadStreamFinishRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionUploadStreamFinishResponse
            {
                ResultSetHandle = ResultHandle,
                ResultDescriptor = new ResultSetDescriptor { QueryId = ExecutedQueryId },
            });
        _driver.ConnectionUploadStreamAbortAsync(Arg.Any<ConnectionUploadStreamAbortRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionUploadStreamAbortResponse());
    }

    private static ExecuteQueryResponse SingleResult(string queryId, long? rowsAffected = null)
    {
        var descriptor = new ResultSetDescriptor { QueryId = queryId };
        if (rowsAffected is { } rows)
            descriptor.RowsAffected = rows;

        return new ExecuteQueryResponse
        {
            Single = new ResultSetResponse { ResultSetHandle = ResultHandle, ResultDescriptor = descriptor },
        };
    }

    private static ExecuteQueryResponse MultiResult(string parentQueryId, params string[] childQueryIds)
    {
        var multi = new MultiStatementResult { Parent = new ResultSetDescriptor { QueryId = parentQueryId } };
        multi.QueryIds.Add(childQueryIds);
        return new ExecuteQueryResponse { Multi = multi };
    }

    private void ServeMulti(ExecuteQueryResponse response) =>
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(response);

    private void ServeChild(string queryId, long handleId, long? rowsAffected)
    {
        var descriptor = new ResultSetDescriptor { QueryId = queryId };
        if (rowsAffected is { } rows)
            descriptor.RowsAffected = rows;

        _driver.ConnectionGetResultSetAsync(Arg.Is<ConnectionGetResultSetRequest>(request => request.QueryId == queryId), Arg.Any<CancellationToken>())
            .Returns(new ResultSetResponse { ResultSetHandle = new ResultSetHandle { Id = handleId, Magic = handleId }, ResultDescriptor = descriptor });
    }

    private void UpdateCountsAreTheRowsAffected() =>
        _statementInterpreter.CalculateUpdateCount(Arg.Any<ResultSetDescriptor>()).Returns(call => (int)call.Arg<ResultSetDescriptor>().RowsAffected);

    private void WireCreateMultiResultSet()
    {
        _readerFactory.CreateMultiResultSet(default!, default!, default!).ReturnsForAnyArgs(call =>
            new SnowflakeMultiStatementResultSet(
                call.ArgAt<string>(0),
                call.ArgAt<IReadOnlyList<string>>(1),
                call.ArgAt<Func<string, CancellationToken, Task<ISnowflakeResultSet>>>(2),
                NullLogger<SnowflakeMultiStatementResultSet>.Instance));
        _readerFactory.Create(Arg.Any<ISnowflakeResultSet>()).Returns(_reader);
    }

    private async Task<Func<string, CancellationToken, Task<ISnowflakeResultSet>>> OpenMultiReaderAsync(string firstChild, string secondChild, CancellationToken cancellationToken)
    {
        ServeMulti(MultiResult(ExecutedQueryId, firstChild, secondChild));
        ServeChild(firstChild, handleId: 11, rowsAffected: null);
        UnitStreamRpcs.ServeGetStream(_driver, new FakeArrowArrayStream(BatchSchema));
        _readerFactory.CreateResultSet(default!, default!, default, default!, default).ReturnsForAnyArgs(Substitute.For<ISnowflakeResultSet>());
        Func<string, CancellationToken, Task<ISnowflakeResultSet>>? opener = null;
        _readerFactory.CreateMultiResultSet(default!, default!, default!).ReturnsForAnyArgs(call =>
        {
            opener = call.ArgAt<Func<string, CancellationToken, Task<ISnowflakeResultSet>>>(2);
            return new SnowflakeMultiStatementResultSet(
                call.ArgAt<string>(0),
                call.ArgAt<IReadOnlyList<string>>(1),
                opener,
                NullLogger<SnowflakeMultiStatementResultSet>.Instance);
        });
        _readerFactory.Create(Arg.Any<ISnowflakeResultSet>()).Returns(_reader);

        await _statement.ExecuteReaderAsync(PlainCtx, cancellationToken).ConfigureAwait(false);

        _driver.ClearReceivedCalls();
        return opener!;
    }

    private static ServiceException ServerError(string message, int vendorCode, string queryId) =>
        new(new DriverException { Message = message, VendorCode = vendorCode, SqlState = "42000", QueryId = queryId });

    private static TaskCompletionSource<bool> Signal() => new(TaskCreationOptions.RunContinuationsAsynchronously);

    private static byte[] ReadBindings(QueryBindings bindings)
    {
        var pointer = bindings.BindingTypeCase == QueryBindings.BindingTypeOneofCase.Csv ? bindings.Csv : bindings.Json;
        var copy = new byte[pointer.Length];
        Marshal.Copy(PtrCodec.Decode64(pointer.Value.Span), copy, 0, copy.Length);
        return copy;
    }

    private static ParameterBindings Bindings(params SnowflakeDbParameter[] parameters)
    {
        var collection = new SnowflakeDbParameterCollection();
        foreach (var parameter in parameters)
            collection.Add(parameter);

        return ParameterBindings.Resolve(collection);
    }

    private static ServiceException StageBindingFailure() =>
        new(new DriverException { Message = "stage binding is disabled", Kind = ErrorKind.StageBinding });

    private void StageBindingThresholdIs(long threshold) => StageBindingThresholdSettingIs(new ConfigSetting { IntValue = threshold });

    private void StageBindingThresholdSettingIs(ConfigSetting? setting) =>
        _driver.ConnectionGetParameterAsync(Arg.Is<ConnectionGetParameterRequest>(request => request.Key == "CLIENT_STAGE_ARRAY_BINDING_THRESHOLD"), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = setting });

    private void SessionTimeZoneIs(string timeZone) =>
        _driver.ConnectionGetParameterAsync(Arg.Is<ConnectionGetParameterRequest>(request => request.Key == "TIMEZONE"), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = new ConfigSetting { StringValue = timeZone } });

    /// <summary>Records each execution's bindings, read while the call runs; the first calls fail with <paramref name="failures"/>.</summary>
    private List<(QueryBindings.BindingTypeOneofCase Encoding, byte[] Bytes)> RecordSentBindings(params Exception[] failures)
    {
        var sent = new List<(QueryBindings.BindingTypeOneofCase Encoding, byte[] Bytes)>();
        _driver.StatementExecuteQueryAsync(Arg.Any<StatementExecuteQueryRequest>(), Arg.Any<CancellationToken>()).Returns(call =>
        {
            var bindings = call.Arg<StatementExecuteQueryRequest>().Bindings;
            sent.Add((bindings.BindingTypeCase, ReadBindings(bindings)));
            return sent.Count <= failures.Length
                ? Task.FromException<ExecuteQueryResponse>(failures[sent.Count - 1])
                : Task.FromResult(SingleResult(ExecutedQueryId));
        });
        return sent;
    }

    private static async Task<T> HangAsync<T>(TaskCompletionSource<bool> started, CancellationToken cancellationToken)
    {
        started.TrySetResult(true);
        await Task.Delay(Timeout.Infinite, cancellationToken).ConfigureAwait(false);
        return default!;
    }

    private static async Task<T> TransportFailureOnCancellationAsync<T>(TaskCompletionSource<bool> started, CancellationToken cancellationToken)
    {
        started.TrySetResult(true);
        var cancelled = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        using (cancellationToken.Register(() => cancelled.TrySetResult(true)))
            await cancelled.Task.ConfigureAwait(false);

        throw new TransportException("transport closed by cancellation");
    }

    private static ServiceException CoreCancellation(string? queryId, CancellationAbortOutcome? outcome)
    {
        var error = new DriverException { Message = "cancelled", Kind = ErrorKind.Cancelled };
        if (queryId is not null)
            error.QueryId = queryId;
        if (outcome is { } abortOutcome)
            error.CancellationAbortOutcome = abortOutcome;

        return new ServiceException(error);
    }

    /// <summary>Makes every poller wait last until its token is cancelled; the result completes when a wait starts.</summary>
    private TaskCompletionSource<bool> PollerWaitsUntilCancelled()
    {
        var started = Signal();
        _poller.WaitUntilFinishedAsync(default!, default, default)
            .ReturnsForAnyArgs(call => HangAsync<bool>(started, call.ArgAt<CancellationToken>(2)));
        return started;
    }
}
