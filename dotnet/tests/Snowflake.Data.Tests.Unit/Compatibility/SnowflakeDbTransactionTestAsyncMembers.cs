#if !NETFRAMEWORK
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;

namespace Snowflake.Data.Tests.Unit;

[Trait("Category", "Unit")]
public sealed partial class SnowflakeDbTransactionTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncDelegatesToInnerAsync()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        using var cts = new CancellationTokenSource();

        await transaction.CommitAsync(cts.Token).ConfigureAwait(false);

        await _inner.Received(1).CommitAsync(cts.Token).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task RollbackAsyncDelegatesToInnerAsync()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        using var cts = new CancellationTokenSource();

        await transaction.RollbackAsync(cts.Token).ConfigureAwait(false);

        await _inner.Received(1).RollbackAsync(cts.Token).ConfigureAwait(false);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("CommitAsync")]
    [InlineData("RollbackAsync")]
    public async Task CarrierFromInnerBecomesSnowflakeDbExceptionWithCoreErrorCodeAsync(string operation)
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        var failure = new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "boom");
        _inner.CommitAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));
        _inner.RollbackAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));

        var exception = operation switch
        {
            "CommitAsync" => await Assert.ThrowsAsync<SnowflakeDbException>(() => transaction.CommitAsync(CancellationToken.None)).ConfigureAwait(false),
            _ => await Assert.ThrowsAsync<SnowflakeDbException>(() => transaction.RollbackAsync(CancellationToken.None)).ConfigureAwait(false),
        };

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancellationFromInnerPropagatesUnchangedAsync()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        var failure = new OperationCanceledException("canceled");
        _inner.CommitAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));

        var thrown = await Assert.ThrowsAnyAsync<OperationCanceledException>(() => transaction.CommitAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Same(failure, thrown);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task NonSnowflakeExceptionFromInnerPropagatesUnchangedAsync()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        var failure = new InvalidOperationException("unexpected");
        _inner.When(x => x.Commit()).Throw(failure);
        _inner.RollbackAsync(Arg.Any<CancellationToken>()).Returns(Task.FromException(failure));

        Assert.Same(failure, Assert.Throws<InvalidOperationException>(transaction.Commit));
        Assert.Same(failure, await Assert.ThrowsAsync<InvalidOperationException>(() => transaction.RollbackAsync(CancellationToken.None)).ConfigureAwait(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CommitAsyncWithCanceledTokenSendsNothingAsync()
    {
        using var connection = NewOpenConnection();
        using var transaction = NewTransaction(connection);
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync().ConfigureAwait(false);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => transaction.CommitAsync(cts.Token)).ConfigureAwait(false);

        _ = _inner.DidNotReceiveWithAnyArgs().CommitAsync(default);
        _inner.DidNotReceive().Commit();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task DisposeAsyncRollsBackOrAbandonsInnerOnceAsync()
    {
        using var connection = NewOpenConnection();
        var transaction = NewTransaction(connection);

        await transaction.DisposeAsync().ConfigureAwait(false);
        await transaction.DisposeAsync().ConfigureAwait(false);
        transaction.Dispose();

        await _inner.Received(1).RollbackOrAbandonAsync(Arg.Any<CancellationToken>()).ConfigureAwait(false);
        _inner.DidNotReceive().RollbackOrAbandon();
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public async Task DisposeAsyncExcludesSessionFromPoolingOnlyWhenRollbackFailsAsync(bool rollbackFails)
    {
        using var connection = NewOpenConnection();
        var session = connection.Session!;
        _inner.RollbackOrAbandonAsync(Arg.Any<CancellationToken>()).Returns(Task.FromResult(rollbackFails));
        var transaction = NewTransaction(connection);

        await transaction.DisposeAsync().ConfigureAwait(false);

        Assert.Equal(rollbackFails, session.PreventPooling);
    }
}
#endif
