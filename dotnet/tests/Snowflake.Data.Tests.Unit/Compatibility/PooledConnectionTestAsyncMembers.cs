#if !NETFRAMEWORK
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Session;

[Trait("Category", "Unit")]
public sealed partial class PooledConnectionTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ChangeDatabaseAsyncSendsTheNameWithTheCallerTokenAsync()
    {
        var opened = Opened("account=change-database-async", NoReuseRegistry());
        using var cancellation = new CancellationTokenSource();

        await opened.Connection.ChangeDatabaseAsync("Other Db", cancellation.Token).ConfigureAwait(false);

        _ = opened.Driver.Received(1).ConnectionUseDatabaseAsync(
            Arg.Is<ConnectionUseDatabaseRequest>(request => request.ConnHandle == opened.Conn && request.Database == "Other Db"),
            cancellation.Token);
        opened.Driver.DidNotReceive().ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ChangeDatabaseAsyncThrowsWhenTheConnectionIsNotOpenAsync(bool broken)
    {
        var opened = broken
            ? Broken("account=change-database-async-broken")
            : Prepared("account=change-database-async-closed", NoReuseRegistry());

        var thrown = await Assert.ThrowsAsync<SnowflakeConnectionException>(() => opened.Connection.ChangeDatabaseAsync("DB", CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), thrown.ErrorCode);
        _ = opened.Driver.DidNotReceive().ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ChangeDatabaseAsyncThrowsAPublicExceptionWhenSfCoreFailsAsync()
    {
        var opened = Opened("account=change-database-async-fails", NoReuseRegistry());
        opened.Driver.ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUseDatabaseResponse>(DatabaseDoesNotExist()));

        var thrown = await Assert.ThrowsAsync<SnowflakeQueryException>(() => opened.Connection.ChangeDatabaseAsync("missing", CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(2043, thrown.ErrorCode);
        Assert.Equal("02000", thrown.SqlState);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledChangeDatabaseAsyncThrowsOperationCanceledExceptionAsync()
    {
        var opened = Opened("account=change-database-async-cancelled", NoReuseRegistry());
        using var cancellation = new CancellationTokenSource();
        opened.Driver.ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            cancellation.Cancel();
            return Task.FromException<ConnectionUseDatabaseResponse>(new ServiceException(new DriverException { Kind = ErrorKind.Cancelled, Message = "cancelled" }));
        });

        var thrown = await Assert.ThrowsAsync<OperationCanceledException>(() => opened.Connection.ChangeDatabaseAsync("DB", cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(cancellation.Token, thrown.CancellationToken);
        Assert.Null(thrown.InnerException);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ChangeDatabaseAsyncThrowsWhileACloseIsInProgressAsync()
    {
        var opened = Opened("account=change-database-async-during-close", NoReuseRegistry());
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        GateFirstClose(opened.Driver, closing, finish, null);

        var close = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));
        var thrown = await Record.ExceptionAsync(() => opened.Connection.ChangeDatabaseAsync("DB", CancellationToken.None)).ConfigureAwait(false);
        finish.Set();
        await close.ConfigureAwait(false);

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), Assert.IsType<SnowflakeConnectionException>(thrown).ErrorCode);
        _ = opened.Driver.DidNotReceive().ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AChangeDatabaseAsyncThatFindsTheSessionGoneClosesTheSessionOnReleaseAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=change-database-async-gone;minPoolSize=0", registry);
        var session = opened.Connection.Session!;
        opened.Driver.ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionUseDatabaseResponse>(SessionGone()));

        await Assert.ThrowsAsync<SnowflakeConnectionException>(() => opened.Connection.ChangeDatabaseAsync("DB", CancellationToken.None)).ConfigureAwait(false);

        Assert.True(session.PreventPooling);
        await opened.Connection.CloseAsync(CancellationToken.None).ConfigureAwait(false);
        Assert.True(session.IsReleased);
        Assert.Equal(0, registry.CurrentPoolSize());
    }
}
#endif
