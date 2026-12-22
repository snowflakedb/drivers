using Microsoft.Extensions.Logging;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit.Core;

[Trait("Category", "Unit")]
public sealed class SnowflakeTransactionTest
{
    private static readonly ConnectionHandle ConnHandle = new() { Id = 2, Magic = 202 };

    private readonly IConnectionHandleWrapper _connection = Substitute.For<IConnectionHandleWrapper>();
    private readonly ISnowflakeStatement _statement = Substitute.For<ISnowflakeStatement>();
    private readonly IDatabaseDriverService _driver = Substitute.For<IDatabaseDriverService>();
    private readonly SnowflakeTransaction _transaction;

    public SnowflakeTransactionTest()
    {
        _connection.ConnHandle.Returns(ConnHandle);
        _driver.ConnectionCommit(Arg.Any<ConnectionCommitRequest>()).Returns(new ConnectionCommitResponse());
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(new ConnectionRollbackResponse());
        _driver.ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionCommitResponse());
        _driver.ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionRollbackResponse());
        _statement.ExecuteNonQueryAsync(Arg.Any<SnowflakeStatementCtx>(), Arg.Any<System.Diagnostics.Activity?>(), Arg.Any<CancellationToken>())
            .Returns(0);
        _transaction = new SnowflakeTransaction(_connection, () => _statement, _driver, Substitute.For<ILogger<SnowflakeTransaction>>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginExecutesBeginStatementThenBecomesActive()
    {
        Assert.Equal(TransactionState.Pending, _transaction.State);

        _transaction.Begin();

        Assert.Equal(TransactionState.Active, _transaction.State);
        _statement.Received(1).ExecuteNonQuery(
            Arg.Is<SnowflakeStatementCtx>(ctx => ctx.CommandText == "BEGIN" && !ctx.DescribeOnly && ctx.Bindings.IsEmpty),
            null);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginAsyncExecutesBeginStatementThenBecomesActiveAsync()
    {
        using var cts = new CancellationTokenSource();

        await _transaction.BeginAsync(cts.Token).ConfigureAwait(false);

        Assert.Equal(TransactionState.Active, _transaction.State);
        await _statement.Received(1).ExecuteNonQueryAsync(
            Arg.Is<SnowflakeStatementCtx>(ctx => ctx.CommandText == "BEGIN"),
            null,
            cts.Token).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginFailureAbandonsTransaction()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null)
            .Returns(_ => throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        Assert.Equal(TransactionState.Abandoned, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginDisposesStatement()
    {
        _transaction.Begin();

        _statement.Received(1).Dispose();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginDisposesStatementWhenItFails()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null)
            .Returns(_ => throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        _statement.Received(1).Dispose();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitSendsConnectionCommitWithConnHandleAndBecomesInactive()
    {
        _transaction.Begin();

        _transaction.Commit();

        Assert.Equal(TransactionState.Finished, _transaction.State);
        _driver.Received(1).ConnectionCommit(Arg.Is<ConnectionCommitRequest>(request => request.ConnHandle.Equals(ConnHandle)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncSendsConnectionCommitWithConnHandleAndBecomesInactiveAsync()
    {
        await _transaction.BeginAsync(CancellationToken.None).ConfigureAwait(false);

        await _transaction.CommitAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(TransactionState.Finished, _transaction.State);
        _ = _driver.Received(1).ConnectionCommitAsync(
            Arg.Is<ConnectionCommitRequest>(request => request.ConnHandle.Equals(ConnHandle)),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackSendsConnectionRollbackAndBecomesInactive()
    {
        _transaction.Begin();

        _transaction.Rollback();

        Assert.Equal(TransactionState.Finished, _transaction.State);
        _driver.Received(1).ConnectionRollback(Arg.Is<ConnectionRollbackRequest>(request => request.ConnHandle.Equals(ConnHandle)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackAsyncSendsConnectionRollbackAndBecomesInactiveAsync()
    {
        await _transaction.BeginAsync(CancellationToken.None).ConfigureAwait(false);

        await _transaction.RollbackAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(TransactionState.Finished, _transaction.State);
        _ = _driver.Received(1).ConnectionRollbackAsync(
            Arg.Is<ConnectionRollbackRequest>(request => request.ConnHandle.Equals(ConnHandle)),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitAfterCommitSendsNothing()
    {
        _transaction.Begin();
        _transaction.Commit();

        _transaction.Commit();

        _driver.Received(1).ConnectionCommit(Arg.Any<ConnectionCommitRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackAfterCommitSendsNothing()
    {
        _transaction.Begin();
        _transaction.Commit();

        _transaction.Rollback();

        _driver.DidNotReceiveWithAnyArgs().ConnectionRollback(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitAfterRollbackSendsNothing()
    {
        _transaction.Begin();
        _transaction.Rollback();

        _transaction.Commit();

        _driver.DidNotReceiveWithAnyArgs().ConnectionCommit(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitWithoutBeginSendsNothingAsync()
    {
        _transaction.Commit();
        await _transaction.CommitAsync(CancellationToken.None).ConfigureAwait(false);
        _transaction.Rollback();
        await _transaction.RollbackAsync(CancellationToken.None).ConfigureAwait(false);

        AssertNothingSent();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitFailureKeepsTransactionActiveAndThrowsCarrier()
    {
        _transaction.Begin();
        _driver.ConnectionCommit(Arg.Any<ConnectionCommitRequest>()).Returns(_ => throw new InvalidOperationException("unexpected"));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _transaction.Commit());

        Assert.Equal(TransactionState.Active, _transaction.State);
        Assert.IsType<InvalidOperationException>(exception.InnerException);
        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.VendorCode);
        Assert.DoesNotContain("unexpected", exception.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackFailureKeepsTransactionActive()
    {
        _transaction.Begin();
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new TransportException("transport down"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Rollback());

        Assert.Equal(TransactionState.Active, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitFailureThrowsServerCarrierWithErrorCode()
    {
        _transaction.Begin();
        var error = new DriverException { Message = "commit rejected", VendorCode = 2003, SqlState = "42S02" };
        _driver.ConnectionCommit(Arg.Any<ConnectionCommitRequest>()).Returns(_ => throw new ServiceException(error));

        var exception = Assert.Throws<SnowflakeServerException>(() => _transaction.Commit());

        Assert.Equal(2003, exception.VendorCode);
        Assert.Equal("42S02", exception.SqlState);
        Assert.Equal(TransactionState.Active, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncWithCanceledTokenPropagatesOperationCanceledExceptionAsync()
    {
        _transaction.Begin();
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync().ConfigureAwait(false);
        _driver.ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionCommitResponse>(new OperationCanceledException(cts.Token)));

        var exception = await Assert.ThrowsAnyAsync<OperationCanceledException>(() => _transaction.CommitAsync(cts.Token)).ConfigureAwait(false);

        Assert.Equal(cts.Token, exception.CancellationToken);
        Assert.Equal(TransactionState.Active, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginAsyncWithCanceledTokenPropagatesOperationCanceledExceptionAsync()
    {
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync().ConfigureAwait(false);
        _statement.ExecuteNonQueryAsync(Arg.Any<SnowflakeStatementCtx>(), Arg.Any<System.Diagnostics.Activity?>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<int>(new OperationCanceledException(cts.Token)));

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => _transaction.BeginAsync(cts.Token)).ConfigureAwait(false);

        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        await _driver.Received(1).ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransportFailureRollsBackAndAbandons()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null)
            .Returns(_ => throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, new TransportException("down"), "down"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        _driver.Received(1).ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        Assert.False(_transaction.MayHoldSessionTransaction);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransportFailureAbandonsWhenRollbackFails()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null).Returns(_ => throw new TransportException("down"));
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new TransportException("still down"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        Assert.True(_transaction.MayHoldSessionTransaction);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginAsyncTransportFailureMayHoldSessionTransactionWhenRollbackFailsAsync()
    {
        _statement.ExecuteNonQueryAsync(Arg.Any<SnowflakeStatementCtx>(), Arg.Any<System.Diagnostics.Activity?>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<int>(new TransportException("down")));
        _driver.ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionRollbackResponse>(new TransportException("still down")));

        await Assert.ThrowsAsync<SnowflakeDriverException>(() => _transaction.BeginAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        Assert.True(_transaction.MayHoldSessionTransaction);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginServerRejectionDoesNotRollBack()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null)
            .Returns(_ => throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "rejected"));

        Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        _driver.DidNotReceive().ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitAndRollbackOnAbandonedTransactionThrowInvalidOperationException()
    {
        _transaction.Begin();
        _transaction.Abandon();

        Assert.Throws<InvalidOperationException>(() => _transaction.Commit());
        Assert.Throws<InvalidOperationException>(() => _transaction.Rollback());
        _driver.DidNotReceive().ConnectionCommit(Arg.Any<ConnectionCommitRequest>());
        _driver.DidNotReceive().ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncAndRollbackAsyncOnAbandonedTransactionThrowInvalidOperationExceptionAsync()
    {
        _transaction.Begin();
        _transaction.Abandon();

        await Assert.ThrowsAsync<InvalidOperationException>(() => _transaction.CommitAsync(CancellationToken.None)).ConfigureAwait(false);
        await Assert.ThrowsAsync<InvalidOperationException>(() => _transaction.RollbackAsync(CancellationToken.None)).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbandonAfterCommitKeepsFinishedState()
    {
        _transaction.Begin();
        _transaction.Commit();

        _transaction.Abandon();

        Assert.Equal(TransactionState.Finished, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbandonSendsNothingAndMarksTransactionAbandoned()
    {
        _transaction.Begin();

        _transaction.Abandon();

        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionCommitAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionRollbackAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncPassesCancellationTokenToDriverAsync()
    {
        await _transaction.BeginAsync(CancellationToken.None).ConfigureAwait(false);
        using var cts = new CancellationTokenSource();

        await _transaction.CommitAsync(cts.Token).ConfigureAwait(false);

        _ = _driver.Received(1).ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), cts.Token);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitOnClosedConnectionHandleThrowsExecuteCommandOnClosedConnection()
    {
        _transaction.Begin();
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _transaction.Commit());

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), exception.VendorCode);
        Assert.Equal(TransactionState.Active, _transaction.State);
        _driver.DidNotReceiveWithAnyArgs().ConnectionCommit(default!);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnspecifiedIsolationLevelResolvesToReadCommitted()
    {
        var transaction = NewTransaction(IsolationLevel.Unspecified);

        Assert.Equal(IsolationLevel.ReadCommitted, transaction.IsolationLevel);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(IsolationLevel.ReadUncommitted)]
    [InlineData(IsolationLevel.RepeatableRead)]
    [InlineData(IsolationLevel.Serializable)]
    [InlineData(IsolationLevel.Snapshot)]
    [InlineData(IsolationLevel.Chaos)]
    public async Task BeginWithOtherIsolationLevelThrowsUnsupportedFeatureAsync(IsolationLevel level)
    {
        var transaction = NewTransaction(level);

        var exception = Assert.Throws<SnowflakeDriverException>(() => transaction.Begin());
        var asyncException = await Assert.ThrowsAsync<SnowflakeDriverException>(() => transaction.BeginAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.UNSUPPORTED_FEATURE.GetErrorCode(), exception.VendorCode);
        Assert.Equal(SFError.UNSUPPORTED_FEATURE.GetErrorCode(), asyncException.VendorCode);
        Assert.Equal(TransactionState.Abandoned, transaction.State);
        _statement.DidNotReceiveWithAnyArgs().ExecuteNonQuery(default!, default);
        _ = _statement.DidNotReceiveWithAnyArgs().ExecuteNonQueryAsync(default!, default, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginOnClosedConnectionThrowsExecuteCommandOnClosedConnection()
    {
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), exception.VendorCode);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        _statement.DidNotReceiveWithAnyArgs().ExecuteNonQuery(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonRollsBackActiveTransaction()
    {
        _transaction.Begin();

        var rollbackFailed = _transaction.RollbackOrAbandon();

        Assert.False(rollbackFailed);
        Assert.False(_transaction.MayHoldSessionTransaction);
        Assert.Equal(TransactionState.Finished, _transaction.State);
        _driver.Received(1).ConnectionRollback(Arg.Is<ConnectionRollbackRequest>(request => request.ConnHandle == ConnHandle));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackOrAbandonAsyncRollsBackActiveTransactionAsync()
    {
        _transaction.Begin();

        var rollbackFailed = await _transaction.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.False(rollbackFailed);
        Assert.Equal(TransactionState.Finished, _transaction.State);
        await _driver.Received(1).ConnectionRollbackAsync(Arg.Is<ConnectionRollbackRequest>(request => request.ConnHandle == ConnHandle), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackOrAbandonOnInactiveTransactionSendsNothingAsync()
    {
        var syncRollbackFailed = _transaction.RollbackOrAbandon();
        var asyncRollbackFailed = await _transaction.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.False(syncRollbackFailed);
        Assert.False(asyncRollbackFailed);
        AssertNothingSent();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonOnClosedConnectionAbandons()
    {
        _transaction.Begin();
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var rollbackFailed = _transaction.RollbackOrAbandon();

        Assert.False(rollbackFailed);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        AssertNothingSent();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackOrAbandonAsyncOnClosedConnectionAbandonsAsync()
    {
        _transaction.Begin();
        _connection.ConnHandle.Returns((ConnectionHandle?)null);

        var rollbackFailed = await _transaction.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.False(rollbackFailed);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        AssertNothingSent();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonAbandonsAfterRollbackFailure()
    {
        _transaction.Begin();
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom"));

        var rollbackFailed = _transaction.RollbackOrAbandon();

        Assert.True(rollbackFailed);
        Assert.True(_transaction.MayHoldSessionTransaction);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        _driver.Received(1).ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackOrAbandonAsyncAbandonsAfterRollbackFailureAsync()
    {
        _transaction.Begin();
        _driver.ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionRollbackResponse>(new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom")));

        var rollbackFailed = await _transaction.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.True(rollbackFailed);
        Assert.True(_transaction.MayHoldSessionTransaction);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
        await _driver.Received(1).ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonAbandonsAfterCancellation()
    {
        _transaction.Begin();
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new OperationCanceledException());

        var rollbackFailed = _transaction.RollbackOrAbandon();

        Assert.True(rollbackFailed);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonAbandonsAfterTransportFailure()
    {
        _transaction.Begin();
        _driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new TransportException("transport down"));

        var rollbackFailed = _transaction.RollbackOrAbandon();

        Assert.True(rollbackFailed);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackAfterFailedCommitSendsRollback()
    {
        _transaction.Begin();
        _driver.ConnectionCommit(Arg.Any<ConnectionCommitRequest>()).Returns(_ => throw new TransportException("transport down"));
        Assert.Throws<SnowflakeDriverException>(() => _transaction.Commit());

        _transaction.RollbackOrAbandon();

        Assert.Equal(TransactionState.Finished, _transaction.State);
        _driver.Received(1).ConnectionRollback(Arg.Any<ConnectionRollbackRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitInFlightHoldsFinishingStateAndBlocksConcurrentFinishAsync()
    {
        _transaction.Begin();
        var gate = new TaskCompletionSource<ConnectionCommitResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        _driver.ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>()).Returns(gate.Task);

        var commit = _transaction.CommitAsync(CancellationToken.None);
        Assert.Equal(TransactionState.Finishing, _transaction.State);
        await _transaction.RollbackAsync(CancellationToken.None).ConfigureAwait(false);
        await _transaction.CommitAsync(CancellationToken.None).ConfigureAwait(false);
        await _transaction.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);
        gate.SetResult(new ConnectionCommitResponse());
        await commit.ConfigureAwait(false);

        Assert.Equal(TransactionState.Finished, _transaction.State);
        await _driver.Received(1).ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionRollbackAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task FailedCommitInFlightReturnsTransactionToActiveAsync()
    {
        _transaction.Begin();
        var gate = new TaskCompletionSource<ConnectionCommitResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        _driver.ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>()).Returns(gate.Task);

        var commit = _transaction.CommitAsync(CancellationToken.None);
        gate.SetException(new TransportException("transport down"));

        await Assert.ThrowsAsync<SnowflakeDriverException>(() => commit).ConfigureAwait(false);
        Assert.Equal(TransactionState.Active, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AbandonDuringCommitInFlightIsNotOverwrittenWhenCommitFailsAsync()
    {
        _transaction.Begin();
        var gate = new TaskCompletionSource<ConnectionCommitResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        _driver.ConnectionCommitAsync(Arg.Any<ConnectionCommitRequest>(), Arg.Any<CancellationToken>()).Returns(gate.Task);

        var commit = _transaction.CommitAsync(CancellationToken.None);
        _transaction.Abandon();
        gate.SetException(new TransportException("transport down"));

        await Assert.ThrowsAsync<SnowflakeDriverException>(() => commit).ConfigureAwait(false);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AbandonDuringBeginInFlightMakesSuccessfulBeginThrowClosedConnectionAsync()
    {
        var gate = new TaskCompletionSource<int>(TaskCreationOptions.RunContinuationsAsynchronously);
        _statement.ExecuteNonQueryAsync(Arg.Any<SnowflakeStatementCtx>(), Arg.Any<System.Diagnostics.Activity?>(), Arg.Any<CancellationToken>())
            .Returns(gate.Task);

        var begin = _transaction.BeginAsync(CancellationToken.None);
        Assert.Equal(TransactionState.Pending, _transaction.State);
        _transaction.Abandon();
        gate.SetResult(0);
        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => begin).ConfigureAwait(false);

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), exception.VendorCode);
        Assert.Equal(TransactionState.Abandoned, _transaction.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginFailureWithoutDriverErrorHidesCauseMessage()
    {
        _statement.ExecuteNonQuery(Arg.Any<SnowflakeStatementCtx>(), null).Returns(_ => throw new InvalidOperationException("internal detail"));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _transaction.Begin());

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.VendorCode);
        Assert.IsType<InvalidOperationException>(exception.InnerException);
        Assert.DoesNotContain("internal detail", exception.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAndRollbackOnInactiveTransactionLogWarningAsync()
    {
        var logger = new CapturingLogger();
        var transaction = new SnowflakeTransaction(_connection, () => _statement, _driver, logger);

        transaction.Commit();
        transaction.Rollback();
        await transaction.CommitAsync(CancellationToken.None).ConfigureAwait(false);
        await transaction.RollbackAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(4, logger.Warnings.Count);
        Assert.All(logger.Warnings, warning => Assert.Contains("Pending", warning, StringComparison.Ordinal));
        AssertNothingSent();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CommitAfterCommitLogsWarningWithFinishedState()
    {
        var logger = new CapturingLogger();
        var transaction = new SnowflakeTransaction(_connection, () => _statement, _driver, logger);
        transaction.Begin();
        transaction.Commit();
        Assert.Empty(logger.Warnings);

        transaction.Rollback();

        var warning = Assert.Single(logger.Warnings);
        Assert.Contains("rollback", warning, StringComparison.Ordinal);
        Assert.Contains("Finished", warning, StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RollbackOrAbandonOnInactiveTransactionLogsNothing()
    {
        var logger = new CapturingLogger();
        var transaction = new SnowflakeTransaction(_connection, () => _statement, _driver, logger);

        transaction.RollbackOrAbandon();

        Assert.Empty(logger.Warnings);
    }

    private void AssertNothingSent()
    {
        _driver.DidNotReceiveWithAnyArgs().ConnectionCommit(default!);
        _driver.DidNotReceiveWithAnyArgs().ConnectionRollback(default!);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionCommitAsync(default!, default);
        _ = _driver.DidNotReceiveWithAnyArgs().ConnectionRollbackAsync(default!, default);
    }

    private SnowflakeTransaction NewTransaction(IsolationLevel isolationLevel) =>
        new(_connection, () => _statement, _driver, Substitute.For<ILogger<SnowflakeTransaction>>(), isolationLevel);

    private sealed class CapturingLogger : ILogger<SnowflakeTransaction>
    {
        public List<string> Warnings { get; } = [];

        public IDisposable? BeginScope<TState>(TState state)
            where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => true;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            if (logLevel == LogLevel.Warning)
                Warnings.Add(formatter(state, exception));
        }
    }
}
