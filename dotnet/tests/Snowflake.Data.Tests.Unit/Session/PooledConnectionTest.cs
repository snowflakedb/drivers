using System.Data;
using System.Security;
using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Session;

[Trait("Category", "Unit")]
public sealed partial class PooledConnectionTest
{
    private const string PasscodeMessage =
        "Passcode with MinPoolSize feature of connection pool allowed only for username_password_mfa authentication";

    private const int ConnectionTimeoutCappedByRetryTimeoutEventId = 2016;

    private static readonly TimeSpan GateTimeout = TimeSpan.FromSeconds(10);

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OpenChecksOutASessionAndCloseReturnsTheCountToZero()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var first = Opened("account=a", registry);
        var second = Opened("account=a", registry);
        var other = Opened("account=b", registry);

        Assert.Equal(3, registry.CurrentPoolSize());
        Assert.Equal(2, registry.GetOrCreate(PoolKeyFactory.From("account=a")).CurrentPoolSize);
        Assert.Equal(1, registry.GetOrCreate(PoolKeyFactory.From("account=b")).CurrentPoolSize);
        Assert.InRange(first.Connection.Session!.CreatedAt, DateTimeOffset.UtcNow.AddMinutes(-1), DateTimeOffset.UtcNow.AddMinutes(1));

        AssertSequence(first.Driver, first.Db, first.Conn);
        first.Connection.Close();
        second.Connection.Close();
        other.Connection.Close();

        Assert.Equal(0, registry.CurrentPoolSize());
        Assert.Equal(0, registry.GetOrCreate(PoolKeyFactory.From("account=a")).CurrentPoolSize);
        Assert.Equal(0, registry.GetOrCreate(PoolKeyFactory.From("account=b")).CurrentPoolSize);
        first.Driver.Received(1).ConnectionClose(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == first.Conn));
        first.Driver.Received(1).DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == first.Db));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task OpenAsyncChecksOutASessionAndCloseReturnsTheCountToZeroAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = await OpenedAsync("account=async", registry, CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(1, registry.CurrentPoolSize());
        Assert.Equal(ConnectionState.Open, opened.Connection.State);

        opened.Connection.Close();

        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.Received(1).ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("DatabaseNew")]
    [InlineData("DatabaseInit")]
    [InlineData("ConnectionNew")]
    [InlineData("ConnectionSetOptions")]
    [InlineData("ConnectionInit")]
    [InlineData("ConnectionGetInfo")]
    public void AFailedAcquireReleasesCreatedHandlesAndLeavesTheCountAtZero(string failAt)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var failure = new InvalidOperationException(failAt);
        var opened = Prepared("account=fail", registry, failAt, failure);

        var thrown = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.Open());

        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        AssertReleasedUpTo(opened, failAt);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncAcquireWhoseContextReadFailsLogsTheSessionOutAndReleasesItsHandlesAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var failure = new InvalidOperationException("ConnectionGetInfo");
        var opened = Prepared("account=fail-context-async", registry, "ConnectionGetInfo", failure);
        using var cancellation = new CancellationTokenSource();

        var thrown = await Assert.ThrowsAsync<SnowflakeConnectionException>(() => opened.Connection.OpenAsync(cancellation.Token)).ConfigureAwait(false);

        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        Received.InOrder(() =>
        {
            _ = opened.Driver.ConnectionGetInfoAsync(Arg.Is<ConnectionGetInfoRequest>(request => request.ConnHandle == opened.Conn && request.OmitCredentials), Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
            _ = opened.Driver.ConnectionCloseAsync(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn), Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
            _ = opened.Driver.ConnectionReleaseAsync(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == opened.Conn), Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
            _ = opened.Driver.DatabaseReleaseAsync(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db), Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
        });
        opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailedAcquireAsyncReleasesCreatedHandlesAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var failure = new InvalidOperationException("ConnectionInit");
        var opened = Prepared("account=fail-async", registry, "ConnectionInit", failure);

        var thrown = await Assert.ThrowsAsync<SnowflakeConnectionException>(() => opened.Connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await opened.Driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        await opened.Driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancellingOpenAsyncReleasesTheDatabaseAndKeepsTheTokenAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        using var cancellation = new CancellationTokenSource();
        var opened = Prepared("account=cancel", registry);
        opened.Driver.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>())
            .Returns(call => Task.FromException<DatabaseInitResponse>(new OperationCanceledException(call.Arg<CancellationToken>())));

        var thrown = await Assert.ThrowsAsync<TaskCanceledException>(() => opened.Connection.OpenAsync(cancellation.Token)).ConfigureAwait(false);

        var cause = Assert.IsAssignableFrom<OperationCanceledException>(thrown.InnerException);
        Assert.Equal(cancellation.Token, cause.CancellationToken);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.Received(1).DatabaseReleaseAsync(
            Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db),
            Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        opened.Driver.DidNotReceive().DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
        opened.Driver.DidNotReceive().ConnectionNew(Arg.Any<ConnectionNewRequest>());
        await opened.Driver.DidNotReceive().ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearAllWhileOpenThenCloseReleasesTheDetachedPartition()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=detach", registry);
        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=detach"));

        registry.ClearAll();
        opened.Connection.Close();

        Assert.Equal(0, partition.CurrentPoolSize);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        var fresh = registry.GetOrCreate(PoolKeyFactory.From("account=detach"));
        Assert.NotSame(partition, fresh);
        Assert.Equal(0, fresh.CurrentPoolSize);
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReleasingASessionOnAnotherPartitionThrowsAndKeepsTheSessionCounted()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=owner", registry);
        var other = registry.GetOrCreate(PoolKeyFactory.From("account=other"));

        Assert.Throws<InvalidOperationException>(() => other.Release(opened.Connection.Session!));

        Assert.Equal(1, registry.CurrentPoolSize());
        opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Connection.Close();
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PreventPoolingAfterOpenSetsTheFlagAndASecondCloseReleasesOnce()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=prevent", registry);

        opened.Connection.PreventPooling();

        Assert.True(opened.Connection.Session!.PreventPooling);
        opened.Connection.Close();
        opened.Connection.Close();
        opened.Connection.Dispose();

        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PreventPoolingBeforeOpenThrowsTheLegacyException()
    {
        var opened = Prepared("account=early", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        var exception = Assert.Throws<Exception>(() => opened.Connection.PreventPooling());

        Assert.Equal(
            "Session not yet created for this connection. Unable to prevent the session from pooling",
            exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnInvalidPoolSettingFailsOpenBeforeAnyRpc()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Prepared("maxPoolSize=nope", registry);

        var exception = Assert.Throws<SnowflakeConfigurationException>(() => opened.Connection.Open());

        Assert.Equal(SFError.INVALID_CONNECTION_STRING.GetErrorCode(), exception.ErrorCode);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        Assert.Equal(0, registry.RegisteredKeyCount);
        opened.Driver.DidNotReceive().DatabaseNew(Arg.Any<DatabaseNewRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("passcode=123456")]
    [InlineData("passcodeInPassword=true")]
    public async Task APasscodeWithTheDefaultMinimumFailsOpenBeforeRegisteringAPartitionAsync(string connectionString)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Prepared(connectionString, registry);

        var sync = Assert.Throws<SnowflakeConfigurationException>(() => opened.Connection.Open());
        var async = await Assert.ThrowsAsync<SnowflakeConfigurationException>(() => opened.Connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.All([sync, async], exception =>
        {
            Assert.Equal(SFError.INVALID_CONNECTION_STRING.GetErrorCode(), exception.ErrorCode);
            Assert.Contains(PasscodeMessage, exception.Message, StringComparison.Ordinal);
            Assert.DoesNotContain("123456", exception.ToString(), StringComparison.Ordinal);
        });
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.RegisteredKeyCount);
        Assert.Empty(opened.Driver.ReceivedCalls());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("authenticator=username_password_mfa;passcode=123456")]
    [InlineData("authenticator=USERNAME_PASSWORD_MFA;passcodeInPassword=true")]
    [InlineData("minPoolSize=0;passcode=123456")]
    [InlineData("poolingEnabled=false;passcode=123456")]
    [InlineData("passcode=\"\"")]
    public void AnAllowedPasscodeStillOpensASession(string connectionString)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened(connectionString, registry);

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        var counted = !connectionString.Contains("poolingEnabled=false", StringComparison.Ordinal);
        Assert.Equal(counted ? 1 : 0, registry.CurrentPoolSize());
        Assert.Equal(counted, opened.Connection.Session!.Counted);
        opened.Connection.Dispose();
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedCloseLeavesTheConnectionBrokenWithItsSession()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-fails", registry);
        var failure = new InvalidOperationException("close");
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw failure);

        var thrown = Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), thrown.ErrorCode);
        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.NotNull(opened.Connection.Session);
        Assert.Equal(1, registry.CurrentPoolSize());
        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.DidNotReceive().ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.DidNotReceive().DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CloseRetriesAfterAFailureAndReleasesTheSessionOnce()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-retries", registry);
        var calls = 0;
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
            ++calls == 1 ? throw new InvalidOperationException("close") : new ConnectionCloseResponse());
        Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());

        opened.Connection.Close();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());

        opened.Connection.Close();

        opened.Driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailureFreeingHandlesEndsTheConnectionClosedAndRethrows()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=release-fails", registry);
        var failure = new InvalidOperationException("release");
        opened.Driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(_ => throw failure);

        var thrown = Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), thrown.ErrorCode);
        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
        opened.Connection.Close();
        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailureFreeingHandlesInCloseAsyncEndsTheConnectionClosedAndRethrowsAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=release-fails-async", registry);
        var failure = new InvalidOperationException("release");
        opened.Driver.ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionReleaseResponse>(failure));

        var thrown = await Assert.ThrowsAsync<SnowflakeDbException>(() => opened.Connection.CloseAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), thrown.ErrorCode);
        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        await opened.Connection.CloseAsync(CancellationToken.None).ConfigureAwait(false);
        await opened.Driver.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ABrokenConnectionHasNoHandleAndRejectsOpen()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=broken-open", registry);
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw new InvalidOperationException("close"));
        Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());

        Assert.Null(((IConnectionHandleWrapper)opened.Connection).ConnHandle);
        var thrown = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.Open());

        Assert.Equal(SFError.CONNECTION_BROKEN.GetErrorCode(), thrown.ErrorCode);
        Assert.Null(thrown.SqlState);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.Equal(1, registry.CurrentPoolSize());
        opened.Driver.Received(1).DatabaseNew(Arg.Any<DatabaseNewRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task OpenAsyncOnABrokenConnectionDoesNothingAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=broken-open-async", registry);
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw new InvalidOperationException("close"));
        Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());

        await opened.Connection.OpenAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.Equal(1, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeAfterAFailedCloseDiscardsTheSession()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=dispose-broken", registry);
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw new InvalidOperationException("close"));
        Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);

        opened.Connection.Dispose();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(3).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task DisposeDuringACloseOnAnotherThreadThatFailsFreesTheSessionOnceAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=dispose-during-close", registry);
        var failure = new InvalidOperationException("close");
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        GateFirstClose(opened.Driver, closing, finish, failure);

        var close = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));
        opened.Connection.Dispose();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(1, registry.CurrentPoolSize());

        finish.Set();
        var thrown = await Assert.ThrowsAsync<SnowflakeDbException>(() => close).ConfigureAwait(false);

        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CloseDuringACloseOnAnotherThreadThrowsCloseInProgressAndTheFirstCloseDecidesTheStateAsync(bool firstCloseFails)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-during-close", registry);
        var failure = new InvalidOperationException("close");
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        GateFirstClose(opened.Driver, closing, finish, firstCloseFails ? failure : null);

        var close = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));
        var second = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.Close());

        Assert.Equal(SFError.CONNECTION_CLOSE_IN_PROGRESS.GetErrorCode(), second.ErrorCode);
        Assert.Null(second.SqlState);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        finish.Set();
        if (firstCloseFails)
        {
            Assert.Same(failure, (await Assert.ThrowsAsync<SnowflakeDbException>(() => close).ConfigureAwait(false)).InnerException);
            Assert.Equal(ConnectionState.Broken, opened.Connection.State);
            Assert.NotNull(opened.Connection.Session);
            Assert.Equal(1, registry.CurrentPoolSize());
        }
        else
        {
            await close.ConfigureAwait(false);
            Assert.Equal(ConnectionState.Closed, opened.Connection.State);
            Assert.Null(opened.Connection.Session);
            Assert.Equal(0, registry.CurrentPoolSize());
        }

        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ACloseThatFindsAFailingCloseRunningThrowsCloseInProgressAndLeavesTheSessionForDisposeAsync(bool secondCloseAsync)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-during-failing-close", registry);
        var session = opened.Connection.Session!;
        var failure = new InvalidOperationException("close");
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        GateFirstClose(opened.Driver, closing, finish, failure);

        var first = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));
        var second = await Assert.ThrowsAsync<SnowflakeConnectionException>(
            () => CloseAsync(opened.Connection, secondCloseAsync, CancellationToken.None)).ConfigureAwait(false);
        finish.Set();
        var firstFailure = await Assert.ThrowsAsync<SnowflakeDbException>(() => first).ConfigureAwait(false);

        Assert.Equal(SFError.CONNECTION_CLOSE_IN_PROGRESS.GetErrorCode(), second.ErrorCode);
        Assert.Null(second.SqlState);
        Assert.Same(failure, firstFailure.InnerException);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.Same(session, opened.Connection.Session);
        Assert.False(session.IsReleased);
        Assert.Equal(1, registry.CurrentPoolSize());

        opened.Connection.Dispose();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.True(session.IsReleased);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
        _ = opened.Driver.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ACloseOnAnotherThreadHidesTheHandleWhileTheConnectionStillReportsOpenAsync(bool gateHandleRelease)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=handle-during-close", registry);
        var wrapper = (IConnectionHandleWrapper)opened.Connection;
        Assert.Equal(opened.Conn, wrapper.ConnHandle);
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        if (gateHandleRelease)
            GateDatabaseRelease(opened.Driver, closing, finish);
        else
            GateFirstClose(opened.Driver, closing, finish, null);

        var close = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.Null(wrapper.ConnHandle);
        finish.Set();
        await close.ConfigureAwait(false);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(wrapper.ConnHandle);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AConnectionStillHoldingAReleasedSessionExposesNoHandle()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=handle-after-release", registry);
        var session = opened.Connection.Session!;

        session.Partition.Release(session);

        Assert.True(session.IsReleased);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.Null(((IConnectionHandleWrapper)opened.Connection).ConnHandle);
        opened.Connection.Close();
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeClosesTheSessionOnce()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=dispose", registry);

        opened.Connection.Dispose();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());

        opened.Connection.Dispose();

        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReopeningADisposedConnectionAndDisposingItAgainClosesTheSecondSession()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=reopen", registry);

        opened.Connection.Dispose();
        opened.Connection.Open();

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.Equal(1, registry.CurrentPoolSize());

        opened.Connection.Dispose();

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(2).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        opened.Driver.Received(2).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("poolingEnabled=false")]
    [InlineData("authenticator=externalbrowser")]
    public void ASessionOpenedWithoutPoolingIsNotCounted(string connectionString)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened(connectionString, registry);

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.False(opened.Connection.Session!.Counted);
        Assert.Equal(0, registry.CurrentPoolSize());

        opened.Connection.Close();

        Assert.Equal(0, registry.CurrentPoolSize());
        opened.Driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        opened.Driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheFirstOpenOfAKeyLogsAParameterWarningOnce()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var logger = Substitute.For<ILogger<SnowflakeDbConnection>>();
        logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        var driver = Substitute.For<IDatabaseDriverService>();
        Configure(driver, new DatabaseHandle { Id = 11, Magic = 1 }, new ConnectionHandle { Id = 22, Magic = 2 }, null, null);
        var connection = new SnowflakeDbConnection(driver, "account=warn;connection_timeout=600", registry, logger);

        connection.Open();

        Assert.Equal(1, registry.RegisteredKeyCount);
        logger.Received(1).Log(
            LogLevel.Warning,
            Arg.Is<EventId>(id => id.Id == ConnectionTimeoutCappedByRetryTimeoutEventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AFailedRollbackOnCloseIsSwallowedAndExcludesTheSessionFromPoolingAsync(bool closeAsync)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = OpenedWithTransaction("account=rollback-fails", registry);
        opened.Driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(_ => throw new InvalidOperationException("rollback"));
        opened.Driver.ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionRollbackResponse>(new InvalidOperationException("rollback")));
        var session = opened.Connection.Session!;

        await CloseAsync(opened.Connection, closeAsync, CancellationToken.None).ConfigureAwait(false);

        AssertRolledBackOnce(opened, closeAsync);
        Assert.True(session.PreventPooling);
        Assert.True(session.IsReleased);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.False(opened.Connection.HasActiveExplicitTransaction());
        Assert.Equal(0, registry.CurrentPoolSize());
        AssertClosedOnce(opened, closeAsync);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ASuccessfulRollbackOnCloseLeavesTheSessionPoolableAsync(bool closeAsync)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = OpenedWithTransaction("account=rollback-succeeds", registry);
        var session = opened.Connection.Session!;

        await CloseAsync(opened.Connection, closeAsync, CancellationToken.None).ConfigureAwait(false);

        AssertRolledBackOnce(opened, closeAsync);
        Assert.False(session.PreventPooling);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CloseAsyncClosesTheSessionWithoutBlockingCallsAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-async", registry);
        using var cancellation = new CancellationTokenSource();

        await opened.Connection.CloseAsync(cancellation.Token).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.Received(1).ConnectionCloseAsync(
            Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn),
            cancellation.Token).ConfigureAwait(false);
        AssertClosedOnce(opened, closeAsync: true);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailedCloseAsyncLeavesTheConnectionBrokenAndAnotherCloseAsyncRetriesAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-async-fails", registry);
        var failure = new InvalidOperationException("close");
        var calls = 0;
        opened.Driver.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>())
            .Returns(_ => ++calls == 1 ? Task.FromException<ConnectionCloseResponse>(failure) : Task.FromResult(new ConnectionCloseResponse()));

        var thrown = await Assert.ThrowsAsync<SnowflakeDbException>(() => opened.Connection.CloseAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), thrown.ErrorCode);
        Assert.Same(failure, thrown.InnerException);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.NotNull(opened.Connection.Session);
        Assert.Equal(1, registry.CurrentPoolSize());
        Assert.Null(((IConnectionHandleWrapper)opened.Connection).ConnHandle);
        await opened.Driver.DidNotReceive().ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        using var retry = new CancellationTokenSource();

        await opened.Connection.CloseAsync(retry.Token).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        await opened.Driver.Received(2).ConnectionCloseAsync(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await opened.Driver.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), retry.Token).ConfigureAwait(false);
        await opened.Driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        await opened.Driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledCloseAsyncLeavesTheConnectionBrokenAndThrowsTheTokenAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Opened("account=close-async-cancelled", registry);
        using var cancellation = new CancellationTokenSource();
        opened.Driver.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>())
            .Returns(call =>
            {
                cancellation.Cancel();
                return Task.FromException<ConnectionCloseResponse>(new OperationCanceledException(call.Arg<CancellationToken>()));
            });

        var thrown = await Assert.ThrowsAsync<OperationCanceledException>(() => opened.Connection.CloseAsync(cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(cancellation.Token, thrown.CancellationToken);
        Assert.Equal("Closing the connection was cancelled.", thrown.Message);
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        Assert.NotNull(opened.Connection.Session);
        Assert.Equal(1, registry.CurrentPoolSize());
        await opened.Driver.DidNotReceive().ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await opened.Driver.DidNotReceive().DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnOpenThatFinishesAfterDisposeReleasesItsSessionAndThrowsAsync(bool openAsync)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Prepared("account=disposed-while-opening", registry);
        opened.Driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ =>
        {
            opened.Connection.Dispose();
            return new ConnectionInitResponse();
        });
        opened.Driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            opened.Connection.Dispose();
            return Task.FromResult(new ConnectionInitResponse());
        });

        var thrown = openAsync
            ? await Assert.ThrowsAsync<SnowflakeConnectionException>(() => opened.Connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false)
            : Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.Open());

        AssertClosedWhileOpening(thrown);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        Assert.Null(opened.Connection.Session);
        Assert.Equal(0, registry.CurrentPoolSize());
        if (openAsync)
        {
            await opened.Driver.Received(1).ConnectionCloseAsync(
                Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn),
                Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        }

        AssertClosedOnce(opened, openAsync);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnOpenThatFinishesAfterTheConnectionReopenedReleasesOnlyItsOwnSessionAsync()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = Prepared("account=reopened-while-opening", registry);
        var login = new TaskCompletionSource<ConnectionInitResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        opened.Driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(login.Task);
        var pending = opened.Connection.OpenAsync(CancellationToken.None);

        opened.Connection.Close();
        opened.Connection.Open();
        var current = opened.Connection.Session;
        login.SetResult(new ConnectionInitResponse());
        AssertClosedWhileOpening(await Assert.ThrowsAsync<SnowflakeConnectionException>(() => pending).ConfigureAwait(false));

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.NotNull(current);
        Assert.Same(current, opened.Connection.Session);
        Assert.False(current.IsReleased);
        Assert.Equal(1, registry.CurrentPoolSize());
        await opened.Driver.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnOpenThatFailsAfterTheConnectionReopenedLeavesTheNewTransactionActiveAsync(bool cancelled)
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var opened = PreparedWithTransaction("account=reopened-before-open-fails", registry);
        var login = new TaskCompletionSource<ConnectionInitResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        opened.Driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(login.Task);
        using var cancellation = new CancellationTokenSource();
        var pending = opened.Connection.OpenAsync(cancellation.Token);

        opened.Connection.Close();
        opened.Connection.Open();
        var transaction = Assert.IsType<SnowflakeDbTransaction>(opened.Connection.BeginTransaction());
        if (cancelled)
        {
            cancellation.Cancel();
            login.SetException(new OperationCanceledException(cancellation.Token));
            await Assert.ThrowsAsync<TaskCanceledException>(() => pending).ConfigureAwait(false);
        }
        else
        {
            login.SetException(new InvalidOperationException("login"));
            await Assert.ThrowsAsync<SnowflakeConnectionException>(() => pending).ConfigureAwait(false);
        }

        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.True(opened.Connection.HasActiveExplicitTransaction());
        Assert.Equal(TransactionState.Active, transaction.State);
        Assert.Same(opened.Connection, transaction.Connection);
        Assert.Equal(1, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnOpenThatReadsItsSettingsAfterTheConnectionReopenedLeavesTheNewSettingsAsync()
    {
        const string StaleConnectionString = "account=stale-settings;HonorSessionTimezone=true;allow_number_overflow_as_string=true";
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var driver = Substitute.For<IDatabaseDriverService>();
        Configure(driver, new DatabaseHandle { Id = 11, Magic = 1 }, new ConnectionHandle { Id = 22, Magic = 2 }, null, null);
        using var dsnHandler = new BlockingDsnHandler(StaleConnectionString);
        var connection = new SnowflakeDbConnection(driver, StaleConnectionString, dsnHandler, registry, NullLogger<SnowflakeDbConnection>.Instance);
        var stale = Task.Factory.StartNew(connection.Open, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        Assert.True(dsnHandler.Entered.Wait(TimeSpan.FromSeconds(10)));

        connection.Close();
        connection.ConnectionString = "account=stale-settings";
        connection.Open();
        dsnHandler.Release.Set();
        AssertClosedWhileOpening(await Assert.ThrowsAsync<SnowflakeConnectionException>(() => stale).ConfigureAwait(false));

        var wrapper = (IConnectionHandleWrapper)connection;
        Assert.Equal(ConnectionState.Open, connection.State);
        Assert.False(wrapper.HonorSessionTimezone);
        Assert.False(wrapper.NumberOverflowAsString);
        Assert.Equal(1, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OpenUsesThePartitionOfTheConnectionStringAndNotTheOneALookupWithAPasswordSelects()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        using var password = new SecureString();
        password.AppendChar('p');
        var withPassword = registry.GetOrCreate(PoolKeyFactory.From("account=secret", password));

        var opened = Opened("account=secret", registry);

        Assert.Same(registry.GetOrCreate(PoolKeyFactory.From("account=secret")), opened.Connection.Session!.Partition);
        Assert.NotSame(withPassword, opened.Connection.Session.Partition);
        Assert.Equal(0, withPassword.CurrentPoolSize);
        Assert.Equal(2, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MetadataIsEmptyUntilTheConnectionIsOpen()
    {
        var opened = Prepared("account=metadata-closed", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        Assert.Equal(string.Empty, opened.Connection.Database);
        Assert.Equal(string.Empty, opened.Connection.ServerVersion);
        Assert.Equal(string.Empty, opened.Connection.SessionId);
        opened.Driver.DidNotReceive().ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        opened.Driver.DidNotReceive().ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnOpenConnectionReadsMetadataFromSfCore()
    {
        var opened = Opened("account=metadata-open", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "ANALYTICS", SessionId = 123456789012 });
        opened.Driver.ClearReceivedCalls();

        Assert.Equal("ANALYTICS", opened.Connection.Database);
        Assert.Equal("123456789012", opened.Connection.SessionId);
        Assert.Equal("9.9.9", opened.Connection.ServerVersion);
        Assert.Equal(string.Empty, opened.Connection.DataSource);
        opened.Driver.Received(2).ConnectionGetInfo(Arg.Is<ConnectionGetInfoRequest>(request => request.ConnHandle == opened.Conn && request.OmitCredentials));
        opened.Driver.Received(1).ConnectionGetServerVersion(Arg.Is<ConnectionGetServerVersionRequest>(request => request.ConnHandle == opened.Conn));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DatabaseIsEmptyWhenSfCoreHasNone()
    {
        var opened = Opened("account=metadata-none", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        Assert.Equal(string.Empty, opened.Connection.Database);
        Assert.Equal(string.Empty, opened.Connection.SessionId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MetadataIsEmptyOnABrokenConnection()
    {
        var opened = Broken("account=metadata-broken");
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse { Database = "ANALYTICS", SessionId = 123456789012 });

        Assert.Equal(string.Empty, opened.Connection.Database);
        Assert.Equal(string.Empty, opened.Connection.ServerVersion);
        Assert.Equal(string.Empty, opened.Connection.SessionId);
        opened.Driver.DidNotReceive().ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        opened.Driver.DidNotReceive().ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MetadataIsEmptyAndChangeDatabaseThrowsAfterTheConnectionCloses()
    {
        var opened = Opened("account=metadata-after-close", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse { Database = "ANALYTICS", SessionId = 123456789012 });
        opened.Connection.Close();
        opened.Driver.ClearReceivedCalls();

        Assert.Equal(string.Empty, opened.Connection.Database);
        Assert.Equal(string.Empty, opened.Connection.ServerVersion);
        Assert.Equal(string.Empty, opened.Connection.SessionId);
        var thrown = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.ChangeDatabase("DB"));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), thrown.ErrorCode);
        Assert.Equal(ConnectionState.Closed, opened.Connection.State);
        opened.Driver.DidNotReceive().ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        opened.Driver.DidNotReceive().ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>());
        opened.Driver.DidNotReceive().ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task MetadataIsEmptyAndChangeDatabaseThrowsWhileACloseIsInProgressAsync()
    {
        var opened = Opened("account=metadata-during-close", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse { Database = "ANALYTICS", SessionId = 123456789012 });
        using var closing = new ManualResetEventSlim();
        using var finish = new ManualResetEventSlim();
        GateFirstClose(opened.Driver, closing, finish, null);
        opened.Driver.ClearReceivedCalls();

        var close = Task.Run(() => opened.Connection.Close());
        Assert.True(closing.Wait(GateTimeout));
        var state = opened.Connection.State;
        var database = opened.Connection.Database;
        var serverVersion = opened.Connection.ServerVersion;
        var sessionId = opened.Connection.SessionId;
        var thrown = Record.Exception(() => opened.Connection.ChangeDatabase("DB"));
        finish.Set();
        await close.ConfigureAwait(false);

        Assert.Equal(ConnectionState.Open, state);
        Assert.Equal(string.Empty, database);
        Assert.Equal(string.Empty, serverVersion);
        Assert.Equal(string.Empty, sessionId);
        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), Assert.IsType<SnowflakeConnectionException>(thrown).ErrorCode);
        opened.Driver.DidNotReceive().ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        opened.Driver.DidNotReceive().ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>());
        opened.Driver.DidNotReceive().ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MetadataIsEmptyAndChangeDatabaseThrowsWhileTheConnectionHoldsAReleasedSession()
    {
        var opened = Opened("account=metadata-released-session", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse { Database = "ANALYTICS", SessionId = 123456789012 });
        var session = opened.Connection.Session!;
        session.Partition.Release(session);
        opened.Driver.ClearReceivedCalls();

        Assert.True(session.IsReleased);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
        Assert.Equal(string.Empty, opened.Connection.Database);
        Assert.Equal(string.Empty, opened.Connection.ServerVersion);
        Assert.Equal(string.Empty, opened.Connection.SessionId);
        var thrown = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.ChangeDatabase("DB"));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), thrown.ErrorCode);
        opened.Driver.DidNotReceive().ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        opened.Driver.DidNotReceive().ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>());
        opened.Driver.DidNotReceive().ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(nameof(SnowflakeDbConnection.Database))]
    [InlineData(nameof(SnowflakeDbConnection.SessionId))]
    [InlineData(nameof(SnowflakeDbConnection.ServerVersion))]
    public void AMetadataReadThatSfCoreFailsThrowsAPublicException(string property)
    {
        var opened = Opened("account=metadata-fails", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        var failure = SessionGone();
        opened.Driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ => throw failure);
        opened.Driver.ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>()).Returns(_ => throw failure);

        Func<string> read = property switch
        {
            nameof(SnowflakeDbConnection.Database) => () => opened.Connection.Database,
            nameof(SnowflakeDbConnection.SessionId) => () => opened.Connection.SessionId,
            _ => () => opened.Connection.ServerVersion,
        };

        var thrown = Assert.Throws<SnowflakeConnectionException>(() => read());

        Assert.Equal(SFError.SESSION_GONE.GetErrorCode(), thrown.ErrorCode);
        Assert.Equal("08003", thrown.SqlState);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Other Db", "Other Db")]
    [InlineData("\"MyDb\"", "\"MyDb\"")]
    [InlineData("  ", "  ")]
    [InlineData("", "")]
    [InlineData(null, "")]
    public void ChangeDatabaseSendsTheNameToTheOpenSessionUnchanged(string? name, string sent)
    {
        var opened = Opened("account=change-database", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        opened.Connection.ChangeDatabase(name!);

        opened.Driver.Received(1).ConnectionUseDatabase(
            Arg.Is<ConnectionUseDatabaseRequest>(request => request.ConnHandle == opened.Conn && request.Database == sent));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void ChangeDatabaseThrowsWhenTheConnectionIsNotOpen(bool broken)
    {
        var opened = broken
            ? Broken("account=change-database-broken")
            : Prepared("account=change-database-closed", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        var thrown = Assert.Throws<SnowflakeConnectionException>(() => opened.Connection.ChangeDatabase("DB"));

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode(), thrown.ErrorCode);
        Assert.Equal(broken ? ConnectionState.Broken : ConnectionState.Closed, opened.Connection.State);
        opened.Driver.DidNotReceive().ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ChangeDatabaseThrowsAPublicExceptionWhenSfCoreFails()
    {
        var opened = Opened("account=change-database-fails", new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>()).Returns(_ => throw DatabaseDoesNotExist());

        var thrown = Assert.Throws<SnowflakeQueryException>(() => opened.Connection.ChangeDatabase("missing"));

        Assert.Equal(2043, thrown.ErrorCode);
        Assert.Equal("02000", thrown.SqlState);
        Assert.Equal(ConnectionState.Open, opened.Connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ANullConnectionStringIsStoredAsEmpty()
    {
        var connection = new SnowflakeDbConnection(
            Substitute.For<IDatabaseDriverService>(),
            null!,
            new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));

        Assert.Equal(string.Empty, connection.ConnectionString);
    }

    private static void GateFirstClose(IDatabaseDriverService driver, ManualResetEventSlim closing, ManualResetEventSlim finish, Exception? failure)
    {
        var calls = 0;
        driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
        {
            if (Interlocked.Increment(ref calls) != 1)
                return new ConnectionCloseResponse();

            closing.Set();
            if (!finish.Wait(GateTimeout))
                throw new TimeoutException("The test did not finish the gated close.");

            return failure is null ? new ConnectionCloseResponse() : throw failure;
        });
    }

    private static void GateDatabaseRelease(IDatabaseDriverService driver, ManualResetEventSlim releasing, ManualResetEventSlim finish) =>
        driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(_ =>
        {
            releasing.Set();
            return finish.Wait(GateTimeout)
                ? new DatabaseReleaseResponse()
                : throw new TimeoutException("The test did not finish the gated handle release.");
        });

    private static OpenedConnection Broken(string connectionString)
    {
        var opened = Opened(connectionString, new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance));
        opened.Driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw new InvalidOperationException("close"));
        Assert.Throws<SnowflakeDbException>(() => opened.Connection.Close());
        Assert.Equal(ConnectionState.Broken, opened.Connection.State);
        opened.Driver.ClearReceivedCalls();
        return opened;
    }

    private static ServiceException SessionGone() =>
        new(new DriverException { Kind = ErrorKind.InternalError, Message = "session gone", VendorCode = SFError.SESSION_GONE.GetErrorCode(), SqlState = "08003" });

    private static ServiceException DatabaseDoesNotExist() =>
        new(new DriverException { Kind = ErrorKind.QueryFailed, Message = "Database 'MISSING' does not exist or not authorized.", VendorCode = 2043, SqlState = "02000" });

    private static OpenedConnection Opened(string connectionString, SnowflakeDbConnectionPool.PartitionRegistry registry)
    {
        var opened = Prepared(connectionString, registry);
        opened.Connection.Open();
        return opened;
    }

    private static async Task<OpenedConnection> OpenedAsync(
        string connectionString,
        SnowflakeDbConnectionPool.PartitionRegistry registry,
        CancellationToken cancellationToken)
    {
        var opened = Prepared(connectionString, registry);
        await opened.Connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return opened;
    }

    private static OpenedConnection Prepared(
        string connectionString,
        SnowflakeDbConnectionPool.PartitionRegistry registry,
        string? failAt = null,
        Exception? failure = null)
    {
        var db = new DatabaseHandle { Id = 11, Magic = 1 };
        var conn = new ConnectionHandle { Id = 22, Magic = 2 };
        var driver = Substitute.For<IDatabaseDriverService>();
        Configure(driver, db, conn, failAt, failure);
        return new OpenedConnection(new SnowflakeDbConnection(driver, connectionString, registry), driver, db, conn);
    }

    private static OpenedConnection OpenedWithTransaction(string connectionString, SnowflakeDbConnectionPool.PartitionRegistry registry)
    {
        var opened = PreparedWithTransaction(connectionString, registry);
        opened.Connection.Open();
        opened.Connection.BeginTransaction();
        return opened;
    }

    private static OpenedConnection PreparedWithTransaction(string connectionString, SnowflakeDbConnectionPool.PartitionRegistry registry)
    {
        var db = new DatabaseHandle { Id = 11, Magic = 1 };
        var conn = new ConnectionHandle { Id = 22, Magic = 2 };
        var driver = Substitute.For<IDatabaseDriverService>();
        Configure(driver, db, conn, null, null);
        driver.ConnectionRollback(Arg.Any<ConnectionRollbackRequest>()).Returns(new ConnectionRollbackResponse());
        driver.ConnectionRollbackAsync(Arg.Any<ConnectionRollbackRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionRollbackResponse());
        var connection = new SnowflakeDbConnection(
            driver,
            connectionString,
            DsnHandler.Instance,
            registry,
            NullLogger<SnowflakeDbConnection>.Instance,
            (owner, isolationLevel) => new SnowflakeTransaction(
                owner,
                () => Substitute.For<ISnowflakeStatement>(),
                driver,
                NullLogger<SnowflakeTransaction>.Instance,
                isolationLevel));
        return new OpenedConnection(connection, driver, db, conn);
    }

    private static Task CloseAsync(SnowflakeDbConnection connection, bool closeAsync, CancellationToken cancellationToken)
    {
        if (closeAsync)
            return connection.CloseAsync(cancellationToken);

        connection.Close();
        return Task.CompletedTask;
    }

    private static void AssertClosedOnce(OpenedConnection opened, bool closeAsync)
    {
        if (closeAsync)
        {
            _ = opened.Driver.Received(1).ConnectionCloseAsync(
                Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn),
                Arg.Any<CancellationToken>());
            _ = opened.Driver.Received(1).ConnectionReleaseAsync(
                Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == opened.Conn),
                Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
            _ = opened.Driver.Received(1).DatabaseReleaseAsync(
                Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db),
                Arg.Is<CancellationToken>(token => !token.CanBeCanceled));
            opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
            opened.Driver.DidNotReceive().ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
            opened.Driver.DidNotReceive().DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
            return;
        }

        opened.Driver.Received(1).ConnectionClose(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn));
        opened.Driver.Received(1).ConnectionRelease(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == opened.Conn));
        opened.Driver.Received(1).DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db));
        _ = opened.Driver.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>());
    }

    private static void AssertClosedWhileOpening(SnowflakeConnectionException exception)
    {
        Assert.Equal(SFError.CONNECTION_CLOSED_WHILE_OPENING.GetErrorCode(), exception.ErrorCode);
        Assert.Equal("08006", exception.SqlState);
        Assert.Null(exception.InnerException);
        Assert.Equal(
            "Error: The connection was closed before it finished opening. SqlState: 08006, VendorCode: 270081, QueryId: ",
            exception.Message);
    }

    private static void AssertRolledBackOnce(OpenedConnection opened, bool closeAsync)
    {
        var method = closeAsync ? nameof(IDatabaseDriverService.ConnectionRollbackAsync) : nameof(IDatabaseDriverService.ConnectionRollback);
        var rollback = Assert.Single(
            opened.Driver.ReceivedCalls(),
            call => call.GetMethodInfo().Name.StartsWith(nameof(IDatabaseDriverService.ConnectionRollback), StringComparison.Ordinal));
        Assert.Equal(method, rollback.GetMethodInfo().Name);
        Assert.Equal(opened.Conn, Assert.IsType<ConnectionRollbackRequest>(rollback.GetArguments()[0]).ConnHandle);
    }

    private static void Configure(
        IDatabaseDriverService driver,
        DatabaseHandle db,
        ConnectionHandle conn,
        string? failAt,
        Exception? failure)
    {
        Step(
            failAt == "DatabaseNew",
            () => driver.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(new DatabaseNewResponse { DbHandle = db }),
            () => driver.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(_ => throw failure!));
        Step(
            failAt == "DatabaseInit",
            () => driver.DatabaseInit(Arg.Any<DatabaseInitRequest>()).Returns(new DatabaseInitResponse()),
            () => driver.DatabaseInit(Arg.Any<DatabaseInitRequest>()).Returns(_ => throw failure!));
        Step(
            failAt == "ConnectionNew",
            () => driver.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(new ConnectionNewResponse { ConnHandle = conn }),
            () => driver.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(_ => throw failure!));
        Step(
            failAt == "ConnectionSetOptions",
            () => driver.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(new ConnectionSetOptionsResponse()),
            () => driver.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(_ => throw failure!));
        Step(
            failAt == "ConnectionInit",
            () => driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(new ConnectionInitResponse()),
            () => driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ => throw failure!));
        Step(
            failAt == "ConnectionGetInfo",
            () => driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse()),
            () => driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ => throw failure!));
        driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
        driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(new ConnectionReleaseResponse());
        driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(new DatabaseReleaseResponse());
        driver.ConnectionGetServerVersion(Arg.Any<ConnectionGetServerVersionRequest>()).Returns(new ConnectionGetServerVersionResponse { ServerVersion = "9.9.9" });
        driver.ConnectionUseDatabase(Arg.Any<ConnectionUseDatabaseRequest>()).Returns(new ConnectionUseDatabaseResponse());
        driver.ConnectionUseDatabaseAsync(Arg.Any<ConnectionUseDatabaseRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionUseDatabaseResponse());

        StepAsync(failAt == "DatabaseNew", () => driver.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseNewResponse { DbHandle = db }), () => driver.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<DatabaseNewResponse>(failure!)));
        StepAsync(failAt == "DatabaseInit", () => driver.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseInitResponse()), () => driver.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<DatabaseInitResponse>(failure!)));
        StepAsync(failAt == "ConnectionNew", () => driver.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionNewResponse { ConnHandle = conn }), () => driver.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<ConnectionNewResponse>(failure!)));
        StepAsync(failAt == "ConnectionSetOptions", () => driver.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionSetOptionsResponse()), () => driver.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<ConnectionSetOptionsResponse>(failure!)));
        StepAsync(failAt == "ConnectionInit", () => driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionInitResponse()), () => driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<ConnectionInitResponse>(failure!)));
        StepAsync(failAt == "ConnectionGetInfo", () => driver.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionGetInfoResponse()), () => driver.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(Task.FromException<ConnectionGetInfoResponse>(failure!)));
    }

    private static void Step(bool fail, Action success, Action failAction)
    {
        if (fail)
            failAction();
        else
            success();
    }

    private static void StepAsync(bool fail, Action success, Action failAction)
    {
        if (fail)
            failAction();
        else
            success();
    }

    private static void AssertSequence(IDatabaseDriverService driver, DatabaseHandle db, ConnectionHandle conn)
    {
        Received.InOrder(() =>
        {
            driver.DatabaseNew(Arg.Any<DatabaseNewRequest>());
            driver.DatabaseInit(Arg.Is<DatabaseInitRequest>(request => request.DbHandle == db));
            driver.ConnectionNew(Arg.Any<ConnectionNewRequest>());
            driver.ConnectionSetOptions(Arg.Is<ConnectionSetOptionsRequest>(request => request.ConnHandle == conn && !request.NoConnectionDetails));
            driver.ConnectionInit(Arg.Is<ConnectionInitRequest>(request =>
                request.ConnHandle == conn
                && request.DbHandle == db
                && request.WrapperIdentity.DriverName == ".NET"
                && request.WrapperIdentity.DriverVersion == "7.0.0-rc0"
                && request.WrapperIdentity.LanguageRuntime.Contains(".NET")));
            driver.ConnectionGetInfo(Arg.Is<ConnectionGetInfoRequest>(request => request.ConnHandle == conn && request.OmitCredentials));
        });
    }

    private static void AssertReleasedUpTo(OpenedConnection opened, string failAt)
    {
        var createdDatabase = failAt is not "DatabaseNew";
        var createdConnection = failAt is "ConnectionSetOptions" or "ConnectionInit" or "ConnectionGetInfo";
        if (createdDatabase)
            opened.Driver.Received(1).DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db));
        else
            opened.Driver.DidNotReceive().DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());

        if (createdConnection)
            opened.Driver.Received(1).ConnectionRelease(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == opened.Conn));
        else
            opened.Driver.DidNotReceive().ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());

        if (failAt is "ConnectionGetInfo")
        {
            Received.InOrder(() =>
            {
                opened.Driver.ConnectionClose(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == opened.Conn));
                opened.Driver.ConnectionRelease(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == opened.Conn));
                opened.Driver.DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == opened.Db));
            });
        }
        else
        {
            opened.Driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        }
    }

    private sealed class BlockingDsnHandler : IDsnHandler, IDisposable
    {
        private readonly string _blockedConnectionString;

        internal BlockingDsnHandler(string blockedConnectionString) => _blockedConnectionString = blockedConnectionString;

        internal ManualResetEventSlim Entered { get; } = new();

        internal ManualResetEventSlim Release { get; } = new();

        public void ApplyHandlers(string key, IDsnParamStore store) => DsnHandler.Instance.ApplyHandlers(key, store);

        public bool Load(string connectionString, IDsnParamStore store)
        {
            if (connectionString == _blockedConnectionString)
            {
                Entered.Set();
                Assert.True(Release.Wait(TimeSpan.FromSeconds(10)));
            }

            return DsnHandler.Instance.Load(connectionString, store);
        }

        public IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store) => DsnHandler.Instance.Resolve(store);

        public MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store) => DsnHandler.Instance.ToCoreOptions(store);

        public void Dispose()
        {
            Entered.Dispose();
            Release.Dispose();
        }
    }

    private sealed class OpenedConnection
    {
        internal OpenedConnection(
            SnowflakeDbConnection connection,
            IDatabaseDriverService driver,
            DatabaseHandle db,
            ConnectionHandle conn)
        {
            Connection = connection;
            Driver = driver;
            Db = db;
            Conn = conn;
        }

        internal SnowflakeDbConnection Connection { get; }

        internal IDatabaseDriverService Driver { get; }

        internal DatabaseHandle Db { get; }

        internal ConnectionHandle Conn { get; }
    }
}
