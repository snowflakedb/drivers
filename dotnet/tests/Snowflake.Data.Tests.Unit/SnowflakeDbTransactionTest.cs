using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit;

[Trait("Category", "Unit")]
public sealed partial class SnowflakeDbTransactionTest
{
    private const string ConnectionString = "account=testaccount;user=testuser;password=testpassword";

    private readonly ICoreTransport _transport = Substitute.For<ICoreTransport>();
    private readonly ISnowflakeTransaction _inner = Substitute.For<ISnowflakeTransaction>();

    public SnowflakeDbTransactionTest()
    {
        _transport.HandleMessage(default!, default!, default!).ReturnsForAnyArgs(call => Respond(call.ArgAt<string>(1)));
        _transport.HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call => Task.FromResult(Respond(call.ArgAt<string>(1))));
        _inner.CommitAsync(Arg.Any<CancellationToken>()).Returns(Task.CompletedTask);
        _inner.RollbackAsync(Arg.Any<CancellationToken>()).Returns(Task.CompletedTask);
        _inner.RollbackOrAbandonAsync(Arg.Any<CancellationToken>()).Returns(Task.FromResult(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitDelegatesToInner()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);

        transaction.Commit();

        _inner.Received(1).Commit();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackDelegatesToInner()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);

        transaction.Rollback();

        _inner.Received(1).Rollback();
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Commit")]
    [InlineData("Rollback")]
    public void CarrierFromInnerBecomesSnowflakeDbExceptionWithCoreErrorCode(string operation)
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        var failure = new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom");
        _inner.When(x => x.Commit()).Throw(failure);
        _inner.When(x => x.Rollback()).Throw(failure);

        var exception = operation switch
        {
            "Commit" => Assert.Throws<SnowflakeDbException>(transaction.Commit),
            _ => Assert.Throws<SnowflakeDbException>(transaction.Rollback),
        };

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeAfterFailedCommitRetriesRollbackOnce()
    {
        using var connection = NewOpenConnection();
        var handleWrapper = Substitute.For<IConnectionHandleWrapper>();
        handleWrapper.ConnHandle.Returns(new ConnectionHandle { Id = 2, Magic = 202 });
        var driver = Substitute.For<IDatabaseDriverService>();
        driver.ConnectionCommit(Arg.Any<ConnectionCommitRequest>()).Returns(_ => throw new TransportException("transport down"));
        driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(new ConnectionRollbackResponse());
        var statement = Substitute.For<ISnowflakeStatement>();
        var core = new SnowflakeTransaction(handleWrapper, () => statement, driver, NullLogger<SnowflakeTransaction>.Instance);
        var transaction = new SnowflakeDbTransaction(connection, connection.Session, core);
        transaction.Begin();

        Assert.Throws<SnowflakeDbException>(transaction.Commit);
        transaction.Dispose();
        transaction.Dispose();

        Assert.Equal(TransactionState.Finished, core.State);
        driver.Received(1).ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeAfterCommitSendsNothing()
    {
        using var connection = NewOpenConnection();
        var transaction = NewTransaction(connection);

        transaction.Commit();
        transaction.Dispose();

        _inner.Received(1).Commit();
        _inner.Received(1).RollbackOrAbandon();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeRollsBackOrAbandonsInnerOnce()
    {
        using var connection = NewOpenConnection();
        var transaction = NewTransaction(connection);

        transaction.Dispose();
        transaction.Dispose();

        _inner.Received(1).RollbackOrAbandon();
        _inner.DidNotReceive().Rollback();
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void DisposeExcludesSessionFromPoolingOnlyWhenRollbackFails(bool rollbackFails)
    {
        using var connection = NewOpenConnection();
        var session = connection.Session!;
        _inner.RollbackOrAbandon().Returns(rollbackFails);
        var transaction = NewTransaction(connection);

        transaction.Dispose();

        Assert.Equal(rollbackFails, session.PreventPooling);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginFailureExcludesSessionWhenTransactionMayBeHeldAsync()
    {
        using var connection = NewOpenConnection();
        var session = connection.Session!;
        var failure = new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom");
        _inner.MayHoldSessionTransaction.Returns(true);
        _inner.When(x => x.Begin()).Throw(failure);
        _inner.BeginAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));
        using var syncTransaction = NewTransaction(connection);

        Assert.Throws<SnowflakeDbException>(syncTransaction.Begin);

        Assert.True(session.PreventPooling);
        session.PreventPooling = false;
        using var asyncTransaction = NewTransaction(connection);
        await Assert.ThrowsAsync<SnowflakeDbException>(() => asyncTransaction.BeginAsync(CancellationToken.None)).ConfigureAwait(false);
        Assert.True(session.PreventPooling);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginFailureKeepsSessionPoolableWhenNoTransactionIsHeld()
    {
        using var connection = NewOpenConnection();
        var session = connection.Session!;
        _inner.When(x => x.Begin()).Throw(new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom"));
        using var transaction = NewTransaction(connection);

        Assert.Throws<SnowflakeDbException>(transaction.Begin);

        Assert.False(session.PreventPooling);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailureThatEndsSessionExcludesItEvenAfterConnectionClosed()
    {
        var connection = NewOpenConnection();
        var session = connection.Session!;
        using var transaction = NewTransaction(connection);
        connection.Close();
        _inner.When(x => x.Commit()).Throw(new SnowflakeDriverException(SFError.SESSION_GONE, null, "gone"));

        Assert.ThrowsAny<SnowflakeDbException>(transaction.Commit);

        Assert.True(session.PreventPooling);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Pending", true)]
    [InlineData("Active", true)]
    [InlineData("Finishing", true)]
    [InlineData("Finished", false)]
    public void IsOpenIsTrueUntilInnerIsFinished(string stateName, bool expected)
    {
        var state = EnumShims.Parse<TransactionState>(stateName);
        using var connection = NewConnection();
        _inner.State.Returns(state);
        using var transaction = NewTransaction(connection);

        Assert.Equal(state, transaction.State);
        Assert.Equal(expected, transaction.IsOpen);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IsOpenFollowsInnerStateChanges()
    {
        using var connection = NewConnection();
        _inner.State.Returns(TransactionState.Active, TransactionState.Finished);
        using var transaction = NewTransaction(connection);

        Assert.True(transaction.IsOpen);
        Assert.False(transaction.IsOpen);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginDelegatesToInner()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);

        transaction.Begin();

        _inner.Received(1).Begin();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginAsyncDelegatesToInnerWithTokenAsync()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);
        using var cts = new CancellationTokenSource();
        _inner.BeginAsync(Arg.Any<CancellationToken>()).Returns(Task.CompletedTask);

        await transaction.BeginAsync(cts.Token).ConfigureAwait(false);

        await _inner.Received(1).BeginAsync(cts.Token).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginFailureBecomesSnowflakeDbExceptionAsync()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);
        var failure = new SnowflakeDriverException(SFError.UNSUPPORTED_FEATURE, null);
        _inner.When(x => x.Begin()).Throw(failure);
        _inner.BeginAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));

        var sync = Assert.ThrowsAny<SnowflakeDbException>(transaction.Begin);
        var async = await Assert.ThrowsAnyAsync<SnowflakeDbException>(() => transaction.BeginAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.UNSUPPORTED_FEATURE.GetErrorCode(), sync.ErrorCode);
        Assert.Equal(SFError.UNSUPPORTED_FEATURE.GetErrorCode(), async.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginAsyncWithCanceledTokenSendsNothingAsync()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync().ConfigureAwait(false);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => transaction.BeginAsync(cts.Token)).ConfigureAwait(false);

        _ = _inner.DidNotReceiveWithAnyArgs().BeginAsync(default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SyncNonSnowflakeFailurePropagatesUnchanged()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);
        var failure = new OperationCanceledException("canceled");
        _inner.When(x => x.Rollback()).Throw(failure);

        Assert.Same(failure, Assert.Throws<OperationCanceledException>(transaction.Rollback));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbandonDelegatesToInnerWithoutRollback()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);

        transaction.Abandon();

        _inner.Received(1).Abandon();
        _inner.DidNotReceive().RollbackOrAbandon();
        _inner.DidNotReceive().Rollback();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EndOnConnectionCloseRollsBackOrAbandonsThenAbandons()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);

        transaction.EndOnConnectionClose();

        Received.InOrder(() =>
        {
            _inner.RollbackOrAbandon();
            _inner.Abandon();
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EndOnConnectionCloseDoesNotBlockLaterDispose()
    {
        using var connection = NewConnection();
        var transaction = NewTransaction(connection);

        transaction.EndOnConnectionClose();
        transaction.Dispose();

        _inner.Received(2).RollbackOrAbandon();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionReturnsOwningConnection()
    {
        using var connection = NewConnection();
        using var transaction = NewTransaction(connection);

        Assert.Same(connection, transaction.Connection);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IsolationLevelReturnsInnerLevel()
    {
        using var connection = NewConnection();
        _inner.IsolationLevel.Returns(IsolationLevel.ReadCommitted);
        using var transaction = NewTransaction(connection);

        Assert.Equal(IsolationLevel.ReadCommitted, transaction.IsolationLevel);
    }

    private SnowflakeDbTransaction NewTransaction(SnowflakeDbConnection connection) =>
        new(connection, connection.Session, _inner);

    private SnowflakeDbConnection NewConnection() =>
        new(
            new DatabaseDriverServiceClient(_transport),
            ConnectionString,
            new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance),
            NullLogger<SnowflakeDbConnection>.Instance);

    private SnowflakeDbConnection NewOpenConnection()
    {
        var connection = NewConnection();
        connection.Open();
        return connection;
    }

    private static TransportResponse Respond(string method) => method switch
    {
        "database_new" => Success(new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = 1, Magic = 101 } }),
        "connection_new" => Success(new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = 2, Magic = 202 } }),
        _ => new TransportResponse(TransportResponse.CodeSuccess, new ArraySegment<byte>([]), null!),
    };

    private static TransportResponse Success(Google.Protobuf.IMessage message) =>
        new(TransportResponse.CodeSuccess, new ArraySegment<byte>(Google.Protobuf.MessageExtensions.ToByteArray(message)), null!);
}
