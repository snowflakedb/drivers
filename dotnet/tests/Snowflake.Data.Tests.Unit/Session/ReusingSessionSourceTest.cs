using System.Collections.Concurrent;
using System.Runtime.ExceptionServices;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Session;

[Trait("Category", "Unit")]
public sealed class ReusingSessionSourceTest
{
    private const string WaitTimedOutMessage = "Could not obtain a connection from the pool within a given timeout";

    private static readonly TimeSpan s_patience = TimeSpan.FromSeconds(30);
    private static readonly TimeSpan s_stressLimit = TimeSpan.FromSeconds(60);
    private static readonly TimeSpan s_shortWait = TimeSpan.FromMilliseconds(50);

    private readonly ISnowflakeDbConnectionPoolPartition _owner = Substitute.For<ISnowflakeDbConnectionPoolPartition>();
    private readonly SessionOptions _options = SessionOptions.Load(DsnHandler.Instance, "account=a", NullLogger.Instance);

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AReleasedSessionStaysIdleAndTheNextAcquireReusesIt()
    {
        var source = Source();
        var driver = new FakeDriver();
        var first = source.Acquire(_owner, driver.Service, _options);

        source.Release(first);

        Assert.Equal(1, source.CurrentSize);
        Assert.True(first.IsIdle);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        var second = source.Acquire(_owner, driver.Service, _options);
        Assert.Same(first, second);
        Assert.False(second.IsIdle);
        Assert.Equal(1, driver.OpenedCount);
        driver.Service.Received(2).ConnectionGetInfo(Arg.Is<ConnectionGetInfoRequest>(request => request.OmitCredentials));
        driver.Service.DidNotReceive().ConnectionGetInfo(Arg.Is<ConnectionGetInfoRequest>(request => !request.OmitCredentials));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IdleSessionsAreHandedOutInTheOrderTheyWereReleased()
    {
        var source = Source();
        var driver = new FakeDriver();
        var a = source.Acquire(_owner, driver.Service, _options);
        var b = source.Acquire(_owner, driver.Service, _options);
        var c = source.Acquire(_owner, driver.Service, _options);
        source.Release(b);
        source.Release(a);
        source.Release(c);

        Assert.Same(b, source.Acquire(_owner, driver.Service, _options));
        Assert.Same(a, source.Acquire(_owner, driver.Service, _options));
        Assert.Same(c, source.Acquire(_owner, driver.Service, _options));
        Assert.Equal(3, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReleasingTwiceKeepsTheSessionIdleOnce()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);

        source.Release(session);
        source.Release(session);

        Assert.Same(session, source.Acquire(_owner, driver.Service, _options));
        var other = source.Acquire(_owner, driver.Service, _options);
        Assert.NotSame(session, other);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionThatPreventsPoolingIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);
        session.PreventPooling = true;

        source.Release(session);

        Assert.Equal(0, source.CurrentSize);
        Assert.True(session.IsReleased);
        driver.Service.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        driver.Service.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnIdleSessionMarkedAfterItsReleaseIsClosedAndItsSlotGoesToTheCaller()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var first = source.Acquire(_owner, driver.Service, _options);
        source.Release(first);
        first.PreventPooling = true;

        var second = source.Acquire(_owner, driver.Service, _options);

        Assert.NotSame(first, second);
        Assert.True(first.IsReleased);
        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
        driver.Service.Received(1).ConnectionClose(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == first.ConnHandle));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionWhoseContextChangedIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "PUBLIC" });
        var session = source.Acquire(_owner, driver.Service, _options);
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "OTHER" });

        source.Release(session);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        driver.Service.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("db", "PUBLIC")]
    [InlineData("DB", "")]
    public void ASessionWhoseContextMatchesUnderTheOldDriverRulesIsKeptOnRelease(string database, string schema)
    {
        var source = Source();
        var driver = new FakeDriver();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "PUBLIC", Warehouse = "WH", Role = "R" });
        var session = source.Acquire(_owner, driver.Service, _options);
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = database, Schema = schema, Warehouse = "WH", Role = "R" });

        source.Release(session);

        Assert.True(session.IsIdle);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionWhoseContextCannotBeReadIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ => throw new InvalidOperationException("info"));

        source.Release(session);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncReleaseReadsTheContextAsynchronouslyAndKeepsTheSessionIdleAsync()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);
        using var cancellation = new CancellationTokenSource();

        await source.ReleaseAsync(session, cancellation.Token).ConfigureAwait(false);

        Assert.True(session.IsIdle);
        Assert.Equal(1, source.CurrentSize);
        await driver.Service.Received(1).ConnectionGetInfoAsync(
            Arg.Is<ConnectionGetInfoRequest>(request => request.OmitCredentials),
            cancellation.Token).ConfigureAwait(false);
        driver.Service.Received(1).ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>());
        await driver.Service.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncReleaseOfASessionWhoseContextChangedClosesItWithAsyncCallsAsync()
    {
        var source = Source();
        var driver = new FakeDriver();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "PUBLIC" });
        var session = source.Acquire(_owner, driver.Service, _options);
        driver.Service.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "OTHER" });
        using var cancellation = new CancellationTokenSource();

        await source.ReleaseAsync(session, cancellation.Token).ConfigureAwait(false);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        await driver.Service.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), cancellation.Token).ConfigureAwait(false);
        await driver.Service.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        await driver.Service.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedCloseOfASessionThatCannotBeReusedLeavesItCountedAndRetries()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);
        session.PreventPooling = true;
        var calls = 0;
        driver.Service.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
            ++calls == 1 ? throw new InvalidOperationException("close") : new ConnectionCloseResponse());

        Assert.Throws<InvalidOperationException>(() => source.Release(session));

        Assert.Equal(1, source.CurrentSize);
        source.Release(session);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ARetryAfterAFailedCloseClosesTheSessionEvenWhenItsContextMatchesAgainAsync(bool releaseAsync)
    {
        var source = Source();
        var driver = new FakeDriver();
        var initial = new ConnectionGetInfoResponse { Database = "DB" };
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(initial);
        var session = source.Acquire(_owner, driver.Service, _options);
        var changed = new ConnectionGetInfoResponse { Database = "OTHER" };
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(changed);
        driver.Service.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(changed);
        var calls = 0;
        driver.Service.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
            ++calls == 1 ? throw new InvalidOperationException("close") : new ConnectionCloseResponse());
        driver.Service.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            ++calls == 1 ? Task.FromException<ConnectionCloseResponse>(new InvalidOperationException("close")) : Task.FromResult(new ConnectionCloseResponse()));
        await Assert.ThrowsAsync<InvalidOperationException>(
            () => ReleaseAsync(source, session, releaseAsync, CancellationToken.None)).ConfigureAwait(false);
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(initial);
        driver.Service.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(initial);

        await ReleaseAsync(source, session, releaseAsync, CancellationToken.None).ConfigureAwait(false);

        Assert.True(session.PreventPooling);
        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(2, calls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ACallerAtTheMaximumReceivesTheSessionThatIsReleased()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        source.Release(held);

        Assert.Same(held, Await(waiter));
        Assert.Equal(1, driver.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncCallerAtTheMaximumReceivesTheSessionThatIsReleasedAsync()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false);
        var waiter = source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None);
        WaitUntilWaiting(source, 1);

        source.Release(held);

        Assert.Same(held, await FinishedAsync(waiter, TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.Equal(1, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CallersAtTheMaximumFailAfterTheWaitTimeoutWithTheOldDriverErrorAndLeaveNoStaleWaiter()
    {
        var source = Source(maxPoolSize: 1, waitTimeout: s_shortWait);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);

        for (var i = 0; i < 3; i++)
        {
            var thrown = Assert.Throws<SnowflakeDriverException>(() => source.Acquire(_owner, driver.Service, _options));

            AssertWaitTimedOut(thrown, "Unable to connect. " + WaitTimedOutMessage);
            Assert.Equal(0, source.WaitingCount);
        }

        Assert.Equal(1, source.CurrentSize);
        source.Release(held);
        Assert.True(held.IsIdle);
        Assert.Same(held, source.Acquire(_owner, driver.Service, _options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncCallerAtTheMaximumFailsAfterTheWaitTimeoutWithTheOldDriverErrorAsync()
    {
        var source = Source(maxPoolSize: 1, waitTimeout: s_shortWait);
        var driver = new FakeDriver();
        await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false);

        var thrown = await Assert.ThrowsAsync<SnowflakeDriverException>(
            () => source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None)).ConfigureAwait(false);

        AssertWaitTimedOut(thrown, "Unable to connect");
        Assert.Equal(0, source.WaitingCount);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AWaitTimeoutLongerThanTheLongestSupportedWaitStillWaitsForAReleaseAsync(bool acquireAsync)
    {
        var source = Source(maxPoolSize: 1, waitTimeout: TimeSpan.FromDays(36500));
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var asyncWaiter = acquireAsync ? source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None) : null;
        var syncWaiter = acquireAsync ? null : OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        source.Release(held);

        var woken = asyncWaiter is null
            ? Await(syncWaiter!)
            : await FinishedAsync(asyncWaiter, TestContext.Current.CancellationToken).ConfigureAwait(false);
        Assert.Same(held, woken);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncAcquireWithACancelledTokenTakesNothingAsync()
    {
        var source = Source(maxPoolSize: 2);
        var driver = new FakeDriver();
        var idle = source.Acquire(_owner, driver.Service, _options);
        var held = source.Acquire(_owner, driver.Service, _options);
        source.Release(idle);
        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => source.AcquireAsync(_owner, driver.Service, _options, cancellation.Token)).ConfigureAwait(false);

        Assert.True(idle.IsIdle);
        Assert.False(held.IsReleased);
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledAsyncWaitLeavesNoStaleWaiterAsync()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false);
        using var cancellation = new CancellationTokenSource();
        var waiter = source.AcquireAsync(_owner, driver.Service, _options, cancellation.Token);
        WaitUntilWaiting(source, 1);

        cancellation.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => waiter).ConfigureAwait(false);
        Assert.Equal(0, source.WaitingCount);
        source.Release(held);
        Assert.True(held.IsIdle);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ASessionReleasedAsTheWaitIsCancelledIsEitherTakenOrKeptIdleAsync(bool releaseBeforeCancelCallbacks)
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false);
        using var cancellation = new CancellationTokenSource();
        if (!releaseBeforeCancelCallbacks)
            cancellation.Token.Register(() => source.Release(held));

        var waiter = source.AcquireAsync(_owner, driver.Service, _options, cancellation.Token);
        WaitUntilWaiting(source, 1);
        if (releaseBeforeCancelCallbacks)
            cancellation.Token.Register(() => source.Release(held));

        cancellation.Cancel();

        try
        {
            Assert.Same(held, await FinishedAsync(waiter, TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.False(held.IsIdle);
        }
        catch (OperationCanceledException)
        {
            Assert.True(held.IsIdle);
        }

        Assert.False(held.IsReleased);
        Assert.Equal(0, source.WaitingCount);
        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(1, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionReleasedAsTheWaitTimesOutIsEitherTakenOrKeptIdle()
    {
        var source = Source(maxPoolSize: 1, waitTimeout: TimeSpan.FromMilliseconds(20));
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);
        SpinWait.SpinUntil(() => waiter.IsCompleted, TimeSpan.FromMilliseconds(20));

        source.Release(held);

        try
        {
            Assert.Same(held, Await(waiter));
            Assert.False(held.IsIdle);
        }
        catch (SnowflakeDriverException thrown)
        {
            AssertWaitTimedOut(thrown, "Unable to connect. " + WaitTimedOutMessage);
            Assert.True(held.IsIdle);
        }

        Assert.Equal(0, source.WaitingCount);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnInterruptedWaitLeavesNoWaiterAndNoLeakedSlot()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        waiter.Interrupt();

        Assert.Throws<ThreadInterruptedException>(() => Await(waiter));
        Assert.Equal(0, source.WaitingCount);
        source.Release(held);
        Assert.True(held.IsIdle);
        Assert.Same(held, source.Acquire(_owner, driver.Service, _options));
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ADiscardedSessionWakesAWaiterThatThenOpensANewOne()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        source.Discard(held);

        var woken = Await(waiter);
        Assert.NotSame(held, woken);
        Assert.Equal(2, driver.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncDiscardClosesTheSessionWithAsyncCallsAndWakesAWaiterAsync()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        await source.DiscardAsync(held, CancellationToken.None).ConfigureAwait(false);

        Assert.True(held.IsReleased);
        Assert.NotSame(held, Await(waiter));
        Assert.Equal(2, driver.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
        await driver.Service.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AReleasedSessionThatCannotBeReusedWakesAWaiterThatThenOpensANewOne()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        held.PreventPooling = true;
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        source.Release(held);

        Assert.NotSame(held, Await(waiter));
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedOpenWakesAWaiterThatThenOpensItsOwnSession()
    {
        var source = Source(maxPoolSize: 1);
        var failing = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var failOpen = new ManualResetEventSlim();
        failing.Service.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(_ =>
        {
            openStarted.Set();
            failOpen.Wait(s_patience);
            throw new InvalidOperationException("open");
        });
        var failed = OnThread(() => source.Acquire(_owner, failing.Service, _options));
        Assert.True(openStarted.Wait(s_patience));
        var healthy = new FakeDriver();
        var waiter = OnThread(() => source.Acquire(_owner, healthy.Service, _options));
        WaitUntilWaiting(source, 1);

        failOpen.Set();

        Assert.Throws<InvalidOperationException>(() => Await(failed));
        Assert.NotNull(Await(waiter));
        Assert.Equal(1, healthy.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearClosesIdleSessionsAndClosesBusyOnesWhenTheyReturn()
    {
        var source = Source();
        var driver = new FakeDriver();
        var idle = source.Acquire(_owner, driver.Service, _options);
        var busy = source.Acquire(_owner, driver.Service, _options);
        source.Release(idle);

        source.Clear();

        Assert.True(idle.IsReleased);
        Assert.Equal(1, source.CurrentSize);
        Assert.False(busy.IsReleased);
        source.Release(busy);
        Assert.True(busy.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        driver.Service.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        driver.Service.Received(2).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnAcquireAfterClearOpensANewSession()
    {
        var source = Source();
        var driver = new FakeDriver();
        var before = source.Acquire(_owner, driver.Service, _options);
        source.Release(before);
        source.Clear();

        var after = source.Acquire(_owner, driver.Service, _options);

        Assert.NotSame(before, after);
        source.Release(after);
        Assert.True(after.IsIdle);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearWakesAWaiterWhenItFreesAnIdleSlot()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var busy = source.Acquire(_owner, driver.Service, _options);
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);
        source.Clear();
        Assert.Equal(1, source.WaitingCount);

        source.Release(busy);

        var woken = Await(waiter);
        Assert.NotSame(busy, woken);
        Assert.True(busy.IsReleased);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RetireClosesIdleSessionsAndClosesBusyOnesWhenTheyReturn()
    {
        var source = Source();
        var driver = new FakeDriver();
        var idle = source.Acquire(_owner, driver.Service, _options);
        var busy = source.Acquire(_owner, driver.Service, _options);
        source.Release(idle);

        source.Retire();

        Assert.True(source.IsRetired);
        Assert.True(idle.IsReleased);
        Assert.Equal(1, source.CurrentSize);
        source.Release(busy);
        Assert.True(busy.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        driver.Service.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task RetireFailsAWaiterWithTheWaitTimeoutErrorAndStartsNoOpenAsync(bool acquireAsync)
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        var asyncWaiter = acquireAsync ? source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None) : null;
        var syncWaiter = acquireAsync ? null : OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);

        source.Retire();

        var thrown = asyncWaiter is null
            ? Assert.Throws<SnowflakeDriverException>(() => Await(syncWaiter!))
            : await Assert.ThrowsAsync<SnowflakeDriverException>(() => FinishedAsync(asyncWaiter, TestContext.Current.CancellationToken)).ConfigureAwait(false);
        AssertWaitTimedOut(thrown, acquireAsync ? "Unable to connect" : "Unable to connect. " + WaitTimedOutMessage);
        Assert.Equal(0, source.WaitingCount);
        Assert.Equal(1, driver.OpenedCount);
        source.Release(held);
        Assert.True(held.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAcquireAfterRetireOpensAnUncountedSessionThatIsClosedOnReleaseAsync()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        source.Retire();

        var first = source.Acquire(_owner, driver.Service, _options);
        var second = await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false);

        Assert.False(first.Counted);
        Assert.False(second.Counted);
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
        source.Release(first);
        await source.ReleaseAsync(second, CancellationToken.None).ConfigureAwait(false);
        Assert.True(first.IsReleased);
        Assert.True(second.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionStillOpeningWhenTheSourceRetiresIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var finishOpen = new ManualResetEventSlim();
        driver.Service.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ =>
        {
            openStarted.Set();
            finishOpen.Wait(s_patience);
            return new ConnectionInitResponse();
        });
        var opening = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        Assert.True(openStarted.Wait(s_patience));

        source.Retire();
        finishOpen.Set();
        var session = Await(opening);

        Assert.True(session.Counted);
        Assert.Equal(1, source.CurrentSize);
        source.Release(session);
        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RetiringTwiceClosesEachIdleSessionOnce()
    {
        var source = Source();
        var driver = new FakeDriver();
        var idle = source.Acquire(_owner, driver.Service, _options);
        source.Release(idle);

        source.Retire();
        source.Retire();

        Assert.True(idle.IsReleased);
        driver.Service.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASlowCloseDoesNotBlockOtherCallers()
    {
        var source = Source();
        var driver = new FakeDriver();
        var slow = source.Acquire(_owner, driver.Service, _options);
        slow.PreventPooling = true;
        using var closeStarted = new ManualResetEventSlim();
        using var finishClose = new ManualResetEventSlim();
        driver.Service.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
        {
            closeStarted.Set();
            finishClose.Wait(s_patience);
            return new ConnectionCloseResponse();
        });
        var closing = OnThread(() => source.Release(slow));
        Assert.True(closeStarted.Wait(s_patience));

        var other = Await(OnThread(() => source.Acquire(_owner, driver.Service, _options)));
        Await(OnThread(() => source.Release(other)));

        Assert.False(closing.IsCompleted);
        finishClose.Set();
        Await(closing);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ADiscardWhileAReleaseReadsTheContextClosesTheSessionInsteadOfKeepingIt()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = source.Acquire(_owner, driver.Service, _options);
        using var readStarted = new ManualResetEventSlim();
        using var finishRead = new ManualResetEventSlim();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ =>
        {
            readStarted.Set();
            finishRead.Wait(s_patience);
            return new ConnectionGetInfoResponse();
        });
        var releasing = OnThread(() => source.Release(session));
        Assert.True(readStarted.Wait(s_patience));

        source.Discard(session);
        finishRead.Set();
        Await(releasing);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        driver.Service.Received(1).ConnectionClose(Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == session.ConnHandle));
        driver.Service.Received(1).ConnectionRelease(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == session.ConnHandle));
        driver.Service.Received(1).DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == session.DbHandle));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ADiscardDuringAReleaseWhoseCloseFailsFreesTheSlotForAWaiter()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = source.Acquire(_owner, driver.Service, _options);
        held.PreventPooling = true;
        var failure = new InvalidOperationException("close");
        using var closeStarted = new ManualResetEventSlim();
        using var finishClose = new ManualResetEventSlim();
        var calls = 0;
        driver.Service.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ =>
        {
            if (Interlocked.Increment(ref calls) != 1)
                return new ConnectionCloseResponse();

            closeStarted.Set();
            finishClose.Wait(s_patience);
            throw failure;
        });
        var closing = OnThread(() => source.Release(held));
        Assert.True(closeStarted.Wait(s_patience));

        source.Discard(held);
        var second = Assert.Throws<SnowflakeDriverException>(() => source.Release(held));
        var waiter = OnThread(() => source.Acquire(_owner, driver.Service, _options));
        WaitUntilWaiting(source, 1);
        finishClose.Set();

        Assert.Equal(SFError.CONNECTION_CLOSE_IN_PROGRESS, second.Error);
        Assert.Same(failure, Assert.Throws<InvalidOperationException>(() => Await(closing)));
        var woken = Await(waiter);
        Assert.NotSame(held, woken);
        Assert.True(held.IsReleased);
        Assert.Equal(2, driver.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
        driver.Service.Received(1).ConnectionRelease(Arg.Is<ConnectionReleaseRequest>(request => request.ConnHandle == held.ConnHandle));
        driver.Service.Received(1).DatabaseRelease(Arg.Is<DatabaseReleaseRequest>(request => request.DbHandle == held.DbHandle));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASlowOpenDoesNotBlockOtherCallers()
    {
        var source = Source();
        var slowDriver = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var finishOpen = new ManualResetEventSlim();
        slowDriver.Service.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ =>
        {
            openStarted.Set();
            finishOpen.Wait(s_patience);
            return new ConnectionInitResponse();
        });
        var opening = OnThread(() => source.Acquire(_owner, slowDriver.Service, _options));
        Assert.True(openStarted.Wait(s_patience));
        var driver = new FakeDriver();

        var other = Await(OnThread(() => source.Acquire(_owner, driver.Service, _options)));
        Await(OnThread(() => source.Release(other)));
        Await(OnThread(() => source.Clear()));

        Assert.False(opening.IsCompleted);
        finishOpen.Set();
        Assert.NotNull(Await(opening));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ManyMixedWorkersNeverExceedTheMaximumNorShareASessionAsync()
    {
        const int Max = 4;
        const int Rounds = 40;
        var source = Source(maxPoolSize: Max);
        var driver = new FakeDriver();
        var holders = new ConcurrentDictionary<PooledSession, bool>();
        var held = 0;
        var peak = 0;
        var shared = 0;

        void Take(PooledSession session)
        {
            if (!holders.TryAdd(session, true))
                Interlocked.Increment(ref shared);

            InterlockedMax(ref peak, Interlocked.Increment(ref held));
        }

        void Give(PooledSession session)
        {
            Interlocked.Decrement(ref held);
            holders.TryRemove(session, out _);
        }

        async Task AsyncWorker(int worker)
        {
            for (var round = 0; round < Rounds; round++)
            {
                using var cancellation = new CancellationTokenSource();
                if ((worker + round) % 5 == 0)
                    cancellation.CancelAfter(TimeSpan.FromMilliseconds(1));

                PooledSession session;
                try
                {
                    session = await source.AcquireAsync(_owner, driver.Service, _options, cancellation.Token).ConfigureAwait(false);
                }
                catch (OperationCanceledException)
                {
                    continue;
                }

                Take(session);
                await Task.Yield();
                Give(session);
                switch ((worker + round) % 4)
                {
                    case 0:
                        session.PreventPooling = true;
                        await source.ReleaseAsync(session, CancellationToken.None).ConfigureAwait(false);
                        break;
                    case 1:
                        source.Discard(session);
                        break;
                    default:
                        await source.ReleaseAsync(session, CancellationToken.None).ConfigureAwait(false);
                        break;
                }
            }
        }

        void SyncWorker(int worker)
        {
            for (var round = 0; round < Rounds; round++)
            {
                var session = source.Acquire(_owner, driver.Service, _options);
                Take(session);
                Thread.Yield();
                Give(session);
                if ((worker + round) % 3 == 0)
                    session.PreventPooling = true;

                source.Release(session);
            }
        }

        void Clearer()
        {
            for (var round = 0; round < Rounds; round++)
            {
                source.Clear();
                Thread.Yield();
            }
        }

        var threads = Enumerable.Range(0, 4).Select(worker => OnThread(() => SyncWorker(worker)))
            .Append(OnThread(Clearer))
            .ToArray();
        var tasks = Task.WhenAll(Enumerable.Range(0, 12).Select(worker => Task.Run(() => AsyncWorker(worker))));
        Assert.Same(tasks, await Task.WhenAny(tasks, Task.Delay(s_stressLimit, TestContext.Current.CancellationToken)).ConfigureAwait(false));
        await tasks.ConfigureAwait(false);
        foreach (var thread in threads)
            thread.Get(s_stressLimit);

        Assert.Equal(0, shared);
        Assert.InRange(peak, 1, Max);
        Assert.Equal(0, Volatile.Read(ref held));
        Assert.Equal(0, source.WaitingCount);
        Assert.InRange(source.CurrentSize, 0, Max);
        Assert.Equal(driver.OpenedCount - driver.FreedCount, source.CurrentSize);
        source.Retire();
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(driver.OpenedCount, driver.FreedCount);
    }

    private static ReusingSessionSource Source(int maxPoolSize = 10, TimeSpan? waitTimeout = null) =>
        new(ConnectionPoolConfigParser.Default with
        {
            MaxPoolSize = maxPoolSize,
            WaitingForIdleSessionTimeout = waitTimeout ?? s_patience,
        });

    private static Task ReleaseAsync(ReusingSessionSource source, PooledSession session, bool releaseAsync, CancellationToken cancellationToken)
    {
        if (releaseAsync)
            return source.ReleaseAsync(session, cancellationToken);

        source.Release(session);
        return Task.CompletedTask;
    }

    private static void AssertWaitTimedOut(SnowflakeDriverException thrown, string message)
    {
        Assert.Equal(SFError.INTERNAL_ERROR, thrown.Error);
        Assert.Equal(message, Assert.Single(thrown.Args));
        Assert.Equal(WaitTimedOutMessage, Assert.IsType<TimeoutException>(thrown.InnerException).Message);
    }

    private static void WaitUntilWaiting(ReusingSessionSource source, int count)
    {
        Assert.True(SpinWait.SpinUntil(() => source.WaitingCount == count, s_patience), "The caller did not start waiting.");
    }

    private static Pending<T> OnThread<T>(Func<T> work) => new(work);

    private static Pending<bool> OnThread(Action work) =>
        new(() =>
        {
            work();
            return true;
        });

    private static T Await<T>(Pending<T> pending) => pending.Get();

    private static void Await(Pending<bool> pending) => pending.Get();

    private static async Task<T> FinishedAsync<T>(Task<T> task, CancellationToken cancellationToken)
    {
        Assert.Same(task, await Task.WhenAny(task, Task.Delay(s_patience, cancellationToken)).ConfigureAwait(false));
        return await task.ConfigureAwait(false);
    }

    private static void InterlockedMax(ref int target, int value)
    {
        int current;
        do
        {
            current = Volatile.Read(ref target);
            if (value <= current)
                return;
        }
        while (Interlocked.CompareExchange(ref target, value, current) != current);
    }

    private sealed class FakeDriver
    {
        private static int s_nextId;
        private int _opened;
        private int _freed;

        internal FakeDriver()
        {
            Service = Substitute.For<IDatabaseDriverService>();
            Service.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(_ =>
            {
                Interlocked.Increment(ref _opened);
                return new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = Interlocked.Increment(ref s_nextId), Magic = 1 } };
            });
            Service.DatabaseInit(Arg.Any<DatabaseInitRequest>()).Returns(new DatabaseInitResponse());
            Service.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(_ =>
                new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = Interlocked.Increment(ref s_nextId), Magic = 2 } });
            Service.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(new ConnectionSetOptionsResponse());
            Service.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(new ConnectionInitResponse());
            Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse());
            Service.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
            Service.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(new ConnectionReleaseResponse());
            Service.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(_ =>
            {
                Interlocked.Increment(ref _freed);
                return new DatabaseReleaseResponse();
            });
            Service.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            {
                Interlocked.Increment(ref _opened);
                return Task.FromResult(new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = Interlocked.Increment(ref s_nextId), Magic = 1 } });
            });
            Service.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseInitResponse());
            Service.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
                Task.FromResult(new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = Interlocked.Increment(ref s_nextId), Magic = 2 } }));
            Service.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionSetOptionsResponse());
            Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionInitResponse());
            Service.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionGetInfoResponse());
            Service.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionCloseResponse());
            Service.ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionReleaseResponse());
            Service.DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            {
                Interlocked.Increment(ref _freed);
                return Task.FromResult(new DatabaseReleaseResponse());
            });
        }

        internal IDatabaseDriverService Service { get; }

        internal int OpenedCount => Volatile.Read(ref _opened);

        internal int FreedCount => Volatile.Read(ref _freed);
    }

    private sealed class Pending<T>
    {
        private readonly Thread _thread;
        private T? _value;
        private Exception? _error;

        internal Pending(Func<T> work)
        {
            _thread = new Thread(() =>
            {
                try
                {
                    _value = work();
                }
                catch (Exception exception)
                {
                    _error = exception;
                }
            })
            {
                IsBackground = true,
            };
            _thread.Start();
        }

        internal bool IsCompleted => !_thread.IsAlive;

        internal void Interrupt() => _thread.Interrupt();

        internal T Get() => Get(s_patience);

        internal T Get(TimeSpan patience)
        {
            Assert.True(_thread.Join(patience), "The operation did not finish.");
            if (_error is not null)
                ExceptionDispatchInfo.Capture(_error).Throw();

            return _value!;
        }
    }
}
