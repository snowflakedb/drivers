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

[Collection(TimeSensitiveCollection.Name)]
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
        var first = Acquire(source, driver.Service);

        source.Release(first);

        Assert.Equal(1, source.CurrentSize);
        Assert.True(first.IsIdle);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        var second = Acquire(source, driver.Service);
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
        var a = Acquire(source, driver.Service);
        var b = Acquire(source, driver.Service);
        var c = Acquire(source, driver.Service);
        source.Release(b);
        source.Release(a);
        source.Release(c);

        Assert.Same(b, Acquire(source, driver.Service));
        Assert.Same(a, Acquire(source, driver.Service));
        Assert.Same(c, Acquire(source, driver.Service));
        Assert.Equal(3, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReleasingTwiceKeepsTheSessionIdleOnce()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);

        source.Release(session);
        source.Release(session);

        Assert.Same(session, Acquire(source, driver.Service));
        var other = Acquire(source, driver.Service);
        Assert.NotSame(session, other);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionThatPreventsPoolingIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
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
        var first = Acquire(source, driver.Service);
        source.Release(first);
        first.PreventPooling = true;

        var second = Acquire(source, driver.Service);

        Assert.NotSame(first, second);
        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
        WaitUntilReleased(first);
        driver.Service.Received(1).ConnectionCloseAsync(
            Arg.Is<ConnectionCloseRequest>(request => request.ConnHandle == first.ConnHandle),
            Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionWhoseContextChangedIsClosedOnRelease()
    {
        var source = Source();
        var driver = new FakeDriver();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB", Schema = "PUBLIC" });
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var session = Acquire(source, driver.Service);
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
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var held = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);
        var waiter = AcquireAsync(source, driver.Service, CancellationToken.None);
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
        var held = Acquire(source, driver.Service);

        for (var i = 0; i < 3; i++)
        {
            var thrown = Assert.Throws<SnowflakeDriverException>(() => Acquire(source, driver.Service));

            AssertWaitTimedOut(thrown, "Unable to connect. " + WaitTimedOutMessage);
            Assert.Equal(0, source.WaitingCount);
        }

        Assert.Equal(1, source.CurrentSize);
        source.Release(held);
        Assert.True(held.IsIdle);
        Assert.Same(held, Acquire(source, driver.Service));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncCallerAtTheMaximumFailsAfterTheWaitTimeoutWithTheOldDriverErrorAsync()
    {
        var source = Source(maxPoolSize: 1, waitTimeout: s_shortWait);
        var driver = new FakeDriver();
        await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);

        var thrown = await Assert.ThrowsAsync<SnowflakeDriverException>(
            () => AcquireAsync(source, driver.Service, CancellationToken.None)).ConfigureAwait(false);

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
        var held = Acquire(source, driver.Service);
        var asyncWaiter = acquireAsync ? AcquireAsync(source, driver.Service, CancellationToken.None) : null;
        var syncWaiter = acquireAsync ? null : OnThread(() => Acquire(source, driver.Service));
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
        var idle = Acquire(source, driver.Service);
        var held = Acquire(source, driver.Service);
        source.Release(idle);
        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => AcquireAsync(source, driver.Service, cancellation.Token)).ConfigureAwait(false);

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
        var held = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);
        using var cancellation = new CancellationTokenSource();
        var waiter = AcquireAsync(source, driver.Service, cancellation.Token);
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
        var held = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);
        using var cancellation = new CancellationTokenSource();
        if (!releaseBeforeCancelCallbacks)
            cancellation.Token.Register(() => source.Release(held));

        var waiter = AcquireAsync(source, driver.Service, cancellation.Token);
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
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
        WaitUntilWaiting(source, 1);

        waiter.Interrupt();

        Assert.Throws<ThreadInterruptedException>(() => Await(waiter));
        Assert.Equal(0, source.WaitingCount);
        source.Release(held);
        Assert.True(held.IsIdle);
        Assert.Same(held, Acquire(source, driver.Service));
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ADiscardedSessionWakesAWaiterThatThenOpensANewOne()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var held = Acquire(source, driver.Service);
        held.PreventPooling = true;
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var failed = OnThread(() => Acquire(source, failing.Service));
        Assert.True(openStarted.Wait(s_patience));
        var healthy = new FakeDriver();
        var waiter = OnThread(() => Acquire(source, healthy.Service));
        WaitUntilWaiting(source, 1);

        failOpen.Set();

        Assert.Throws<InvalidOperationException>(() => Await(failed));
        Assert.NotNull(Await(waiter));
        Assert.Equal(1, healthy.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnIdleSessionPastItsExpirationIsDiscardedInsteadOfReused()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var old = Acquire(source, driver.Service);
        source.Release(old);
        clock.Advance(TimeSpan.FromMinutes(10));

        var fresh = Acquire(source, driver.Service);

        Assert.NotSame(old, fresh);
        Assert.Equal(1, source.CurrentSize);
        WaitUntilReleased(old);
        driver.Service.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncAcquireDiscardsAnExpiredIdleSessionAsync()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var old = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);
        source.Release(old);
        clock.Advance(TimeSpan.FromMinutes(11));

        var fresh = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);

        Assert.NotSame(old, fresh);
        WaitUntilReleased(old);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnIdleSessionBeforeItsExpirationIsReused()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        source.Release(session);
        clock.Advance(TimeSpan.FromMinutes(9));

        Assert.Same(session, Acquire(source, driver.Service));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExpirationCountsFromTheOpeningOfTheSessionNotFromItsLastUse()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        for (var i = 0; i < 4; i++)
        {
            clock.Advance(TimeSpan.FromMinutes(2));
            source.Release(session);
            Assert.Same(session, Acquire(source, driver.Service));
        }

        clock.Advance(TimeSpan.FromMinutes(2));
        source.Release(session);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ASessionThatExpiredWhileCheckedOutIsClosedOnReleaseAsync(bool releaseAsync)
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        clock.Advance(TimeSpan.FromMinutes(10));

        await ReleaseAsync(source, session, releaseAsync, TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.True(session.IsReleased);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnInfiniteExpirationTimeoutNeverExpiresASession()
    {
        var clock = new FakeClock();
        var source = Source(expiration: Timeout.InfiniteTimeSpan, clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        source.Release(session);
        clock.Advance(TimeSpan.FromDays(3650));

        source.EvictExpired();

        Assert.Same(session, Acquire(source, driver.Service));
        Assert.False(source.TryRetire());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EvictExpiredClosesOnlyTheExpiredIdleSessionsAndKeepsTheOrderOfTheRest()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var oldest = Acquire(source, driver.Service);
        clock.Advance(TimeSpan.FromMinutes(6));
        var middle = Acquire(source, driver.Service);
        var newest = Acquire(source, driver.Service);
        var busy = Acquire(source, driver.Service);
        source.Release(oldest);
        source.Release(middle);
        source.Release(newest);
        clock.Advance(TimeSpan.FromMinutes(5));

        source.EvictExpired();

        Assert.Equal(3, source.CurrentSize);
        WaitUntilReleased(oldest);
        Assert.False(busy.IsReleased);
        Assert.Same(middle, Acquire(source, driver.Service));
        Assert.Same(newest, Acquire(source, driver.Service));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnExpiredIdleSessionAtTheMaximumLetsTheCallerOpenANewOneWithoutWaiting()
    {
        var clock = new FakeClock();
        var source = Source(maxPoolSize: 1, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var old = Acquire(source, driver.Service);
        source.Release(old);
        clock.Advance(TimeSpan.FromMinutes(10));

        var fresh = Await(OnThread(() => Acquire(source, driver.Service)));

        Assert.NotSame(old, fresh);
        Assert.Equal(2, driver.OpenedCount);
        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ManyWorkersAtTheMaximumAllCompleteWhenEverySessionExpiredAsync()
    {
        const int Max = 10;
        var clock = new FakeClock();
        var source = Source(maxPoolSize: Max, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var held = Enumerable.Range(0, Max).Select(_ => Acquire(source, driver.Service)).ToArray();
        foreach (var session in held)
            source.Release(session);
        clock.Advance(TimeSpan.FromMinutes(11));
        var inUse = 0;
        var peakInUse = 0;
        var peakSize = 0;
        using var stop = new CancellationTokenSource();
        var expirer = Task.Run(() =>
        {
            while (!stop.IsCancellationRequested)
            {
                clock.Advance(TimeSpan.FromMinutes(1));
                source.EvictExpired();
                InterlockedMax(ref peakSize, source.CurrentSize);
                Thread.Yield();
            }
        });
        var workers = Enumerable.Range(0, 40).Select(_ => Task.Run(async () =>
        {
            var session = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);
            InterlockedMax(ref peakInUse, Interlocked.Increment(ref inUse));
            InterlockedMax(ref peakSize, source.CurrentSize);
            await Task.Yield();
            Interlocked.Decrement(ref inUse);
            source.Release(session);
        })).ToArray();

        await FinishedAsync(Task.WhenAll(workers), s_stressLimit, TestContext.Current.CancellationToken).ConfigureAwait(false);
        stop.Cancel();
        await FinishedAsync(expirer, TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.InRange(peakInUse, 1, Max);
        Assert.InRange(peakSize, 0, Max);
        Assert.Equal(0, source.WaitingCount);
        WaitUntilReleased(held);
        Assert.True(
            SpinWait.SpinUntil(() => driver.OpenedCount - driver.FreedCount == source.CurrentSize, s_patience),
            "A session closed in the background was not freed.");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnAcquireThatMeetsExpiredSessionsTakesTheirSlotsWithoutWaitingForTheirCloseAsync(bool acquireAsync)
    {
        var clock = new FakeClock();
        var source = Source(maxPoolSize: 3, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var expired = Enumerable.Range(0, 3).Select(_ => Acquire(source, driver.Service)).ToArray();
        foreach (var session in expired)
            source.Release(session);
        clock.Advance(TimeSpan.FromMinutes(11));
        var finishClose = new TaskCompletionSource<ConnectionCloseResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
        using var closesStarted = new CountdownEvent(expired.Length);
        driver.Service.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            closesStarted.Signal();
            return finishClose.Task;
        });

        var fresh = acquireAsync
            ? await FinishedAsync(AcquireAsync(source, driver.Service, CancellationToken.None), TestContext.Current.CancellationToken).ConfigureAwait(false)
            : Await(OnThread(() => Acquire(source, driver.Service)));

        Assert.NotNull(fresh);
        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(0, source.WaitingCount);
        Assert.True(closesStarted.Wait(s_patience), "The expired sessions were not closed.");
        Assert.All(expired, session => Assert.False(session.IsReleased));
        finishClose.SetResult(new ConnectionCloseResponse());
        WaitUntilReleased(expired);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASourceThatHoldsASessionDoesNotRetire()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        source.Release(session);
        clock.Advance(TimeSpan.FromHours(5));

        Assert.False(source.TryRetire());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnEmptySourceRetiresOnlyAfterTheExpirationTimeoutSinceItsLastUseAsync(bool releaseAsync)
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        clock.Advance(TimeSpan.FromMinutes(5));
        session.PreventPooling = true;
        await ReleaseAsync(source, session, releaseAsync, TestContext.Current.CancellationToken).ConfigureAwait(false);
        clock.Advance(TimeSpan.FromMinutes(9));
        Assert.False(source.TryRetire());

        clock.Advance(TimeSpan.FromMinutes(1));

        Assert.True(source.TryRetire());
        Assert.True(source.TryRetire());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnAcquireFromASourceThatTryRetireRetiredReturnsNullAndOpensNothingAsync(bool acquireAsync)
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        clock.Advance(TimeSpan.FromMinutes(10));
        Assert.True(source.TryRetire());

        var session = acquireAsync
            ? await source.AcquireAsync(_owner, driver.Service, _options, CancellationToken.None).ConfigureAwait(false)
            : source.Acquire(_owner, driver.Service, _options);

        Assert.Null(session);
        Assert.Equal(0, driver.OpenedCount);
        Assert.Equal(0, source.CurrentSize);
        Assert.True(source.IsRetired);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TryRetireLeavesASourceThatRetireStoppedAsItIs()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        source.Retire();
        clock.Advance(TimeSpan.FromHours(1));

        Assert.False(source.TryRetire());
        var session = Acquire(source, driver.Service);
        Assert.False(session.Counted);
        source.Release(session);
        Assert.True(session.IsReleased);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AZeroExpirationTimeoutKeepsNoSessionAndRetiresAnEmptySourceAtOnce()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.Zero, clock: clock);
        var driver = new FakeDriver();
        var first = Acquire(source, driver.Service);

        source.Release(first);

        Assert.True(first.IsReleased);
        Assert.Equal(0, source.CurrentSize);
        var second = Acquire(source, driver.Service);
        Assert.NotSame(first, second);
        Assert.Equal(2, driver.OpenedCount);
        source.Release(second);
        Assert.True(second.IsReleased);
        Assert.True(source.TryRetire());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnEmptySourceWithAnInfiniteExpirationTimeoutRetiresAnHourAfterItsLastUse()
    {
        var clock = new FakeClock();
        var source = Source(expiration: Timeout.InfiniteTimeSpan, clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        session.PreventPooling = true;
        source.Release(session);
        clock.Advance(TimeSpan.FromMinutes(59));
        Assert.False(source.TryRetire());

        clock.Advance(TimeSpan.FromMinutes(1));

        Assert.True(source.TryRetire());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ADiscardCountsAsAUseSoTheSourceDoesNotRetireRightAfterALongCheckout()
    {
        var clock = new FakeClock();
        var source = Source(expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        clock.Advance(TimeSpan.FromHours(1));

        source.Discard(session);

        Assert.False(source.TryRetire());
        clock.Advance(TimeSpan.FromMinutes(10));
        Assert.True(source.TryRetire());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASourceWithAWaiterDoesNotRetire()
    {
        var clock = new FakeClock();
        var source = Source(maxPoolSize: 1, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var held = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
        WaitUntilWaiting(source, 1);
        clock.Advance(TimeSpan.FromHours(1));

        Assert.False(source.TryRetire());

        source.Release(held);
        Assert.NotNull(Await(waiter));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionWhoseContextChangedIsKeptWhenChangedSessionIsOriginalPool()
    {
        var source = Source(changedSession: ChangedSessionBehavior.OriginalPool);
        var driver = new FakeDriver();
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "DB" });
        var session = Acquire(source, driver.Service);
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(
            new ConnectionGetInfoResponse { Database = "OTHER" });

        source.Release(session);

        Assert.True(session.IsIdle);
        driver.Service.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        Assert.Same(session, Acquire(source, driver.Service));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncReleaseKeepsASessionWhoseContextChangedWhenChangedSessionIsOriginalPoolAsync()
    {
        var source = Source(changedSession: ChangedSessionBehavior.OriginalPool);
        var driver = new FakeDriver();
        var session = Acquire(source, driver.Service);
        driver.Service.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(
            new ConnectionGetInfoResponse { Database = "OTHER" });

        await source.ReleaseAsync(session, TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.True(session.IsIdle);
        await driver.Service.DidNotReceive().ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await driver.Service.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        Assert.Same(session, Acquire(source, driver.Service));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheFirstSessionOpensBeforeAnyBackgroundSessionAndTheRestFillTheMinimum()
    {
        var source = Source(minPoolSize: 3);
        var driver = new FakeDriver();
        var backgroundOpensDuringFirstLogin = -1;
        driver.Service.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ =>
        {
            backgroundOpensDuringFirstLogin = driver.AsyncOpenedCount;
            return new ConnectionGetInfoResponse();
        });
        var first = Acquire(source, driver.Service);

        Assert.Equal(0, backgroundOpensDuringFirstLogin);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 2, s_patience), "The background sessions did not open.");

        Assert.Equal(3, source.CurrentSize);
        Assert.Equal(2, driver.AsyncOpenedCount);
        Assert.Equal(3, driver.OpenedCount);
        Assert.False(first.IsIdle);
        var second = Acquire(source, driver.Service);
        Assert.NotSame(first, second);
        Assert.Equal(3, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AnAsyncFirstSessionAlsoStartsTheBackgroundSessionsAsync()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();

        await AcquireAsync(source, driver.Service, TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The background session did not open.");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("")]
    [InlineData("minPoolSize=3")]
    [InlineData("account=a;connection_name=other")]
    [InlineData("account=a;user=u;authenticator=oauth;token_file_path=/snowflake/session/token")]
    public async Task NoBackgroundSessionOpensForOptionsThatReadTheIdentityFromAFileAsync(string connectionString)
    {
        var options = SessionOptions.Load(DsnHandler.Instance, connectionString, NullLogger.Instance);
        var source = Source(minPoolSize: 3);
        var driver = new FakeDriver();

        var first = source.AcquireSession(_owner, driver.Service, options);
        await source.AcquireSessionAsync(_owner, driver.Service, options, TestContext.Current.CancellationToken).ConfigureAwait(false);
        source.Release(first);

        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoBackgroundSessionOpensWhenTheFirstSessionFails()
    {
        var source = Source(minPoolSize: 3);
        var driver = new FakeDriver();
        driver.Service.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ => throw new InvalidOperationException("login"));

        Assert.Throws<InvalidOperationException>(() => Acquire(source, driver.Service));

        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(1, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheMinimumNeverExceedsTheMaximum()
    {
        var source = Source(maxPoolSize: 2, minPoolSize: 5);
        var driver = new FakeDriver();

        Acquire(source, driver.Service);

        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience));
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedBackgroundOpenFreesItsSlotAndLeavesTheFirstSessionUsable()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        var calls = 0;
        driver.Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            ++calls == 1 ? Task.FromException<ConnectionInitResponse>(new InvalidOperationException("login")) : Task.FromResult(new ConnectionInitResponse()));

        var first = Acquire(source, driver.Service);

        Assert.True(SpinWait.SpinUntil(() => source.CurrentSize == 1, s_patience), "The failed slot was not freed.");
        Assert.Equal(0, source.IdleCount);
        source.Release(first);
        Assert.True(first.IsIdle);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ABackgroundSessionGoesToAWaitingCaller()
    {
        var source = Source(maxPoolSize: 2, minPoolSize: 2);
        var driver = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var finishOpen = new ManualResetEventSlim();
        driver.Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(async _ =>
        {
            openStarted.Set();
            await Task.Run(() => finishOpen.Wait(s_patience)).ConfigureAwait(false);
            return new ConnectionInitResponse();
        });
        var first = Acquire(source, driver.Service);
        Assert.True(openStarted.Wait(s_patience));
        var second = OnThread(() => Acquire(source, driver.Service));
        WaitUntilWaiting(source, 1);

        finishOpen.Set();

        var received = Await(second);
        Assert.NotSame(first, received);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedBackgroundOpenAtTheMaximumWakesAWaiterThatThenOpensItsOwnSession()
    {
        var source = Source(maxPoolSize: 2, minPoolSize: 2);
        var driver = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var failOpen = new ManualResetEventSlim();
        driver.Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            openStarted.Set();
            return Task.Run(FailLogin);
        });
        var first = Acquire(source, driver.Service);
        Assert.True(openStarted.Wait(s_patience));
        var waiter = OnThread(() => Acquire(source, driver.Service));
        WaitUntilWaiting(source, 1);

        failOpen.Set();

        var received = Await(waiter);
        Assert.NotSame(first, received);
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(1, driver.AsyncOpenedCount);
        Assert.Equal(3, driver.OpenedCount);

        ConnectionInitResponse FailLogin()
        {
            failOpen.Wait(s_patience);
            throw new InvalidOperationException("login");
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void ABackgroundOpenStillRunningWhenTheSourceIsClearedOrRetiredFinishesAndIsLoggedOut(bool retire)
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        using var openStarted = new ManualResetEventSlim();
        using var finishOpen = new ManualResetEventSlim();
        driver.Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(async call =>
        {
            var cancellationToken = call.Arg<CancellationToken>();
            openStarted.Set();
            await Task.Run(() => finishOpen.Wait(s_patience)).ConfigureAwait(false);
            cancellationToken.ThrowIfCancellationRequested();
            return new ConnectionInitResponse();
        });
        var first = Acquire(source, driver.Service);
        Assert.True(openStarted.Wait(s_patience));

        if (retire)
            source.Retire();
        else
            source.Clear();
        finishOpen.Set();

        Assert.True(SpinWait.SpinUntil(() => source.CurrentSize == 1, s_patience), "The background slot was not freed.");
        Assert.Equal(0, source.IdleCount);
        driver.Service.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        Assert.Equal(1, driver.FreedCount);
        Assert.False(first.IsReleased);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnAcquireThatTakesAnIdleSessionRefillsTheMinimumAfterAFailedBackgroundOpen()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        var calls = 0;
        driver.Service.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            Interlocked.Increment(ref calls) == 1
                ? Task.FromException<ConnectionInitResponse>(new InvalidOperationException("login"))
                : Task.FromResult(new ConnectionInitResponse()));
        var first = Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.CurrentSize == 1, s_patience), "The failed slot was not freed.");
        source.Release(first);

        Assert.Same(first, Acquire(source, driver.Service));

        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The pool was not refilled.");
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(2, driver.AsyncOpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnAcquireThatMeetsExpiredIdleSessionsRefillsTheMinimum()
    {
        var clock = new FakeClock();
        var source = Source(minPoolSize: 2, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var first = Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience));
        source.Release(first);
        clock.Advance(TimeSpan.FromMinutes(10));

        var fresh = Acquire(source, driver.Service);

        Assert.NotSame(first, fresh);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The pool was not refilled.");
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(2, driver.AsyncOpenedCount);
        Assert.Equal(4, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnOpenThatFinishesAfterClearStartsNoBackgroundSessionAndLaterAcquiresStillRefill()
    {
        var source = Source(minPoolSize: 3);
        var slow = new FakeDriver();
        using var loginStarted = new ManualResetEventSlim();
        using var finishLogin = new ManualResetEventSlim();
        slow.Service.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ =>
        {
            loginStarted.Set();
            finishLogin.Wait(s_patience);
            return new ConnectionInitResponse();
        });
        var stale = OnThread(() => Acquire(source, slow.Service));
        Assert.True(loginStarted.Wait(s_patience));
        source.Clear();
        var driver = new FakeDriver();
        var current = Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The background session did not open.");

        finishLogin.Set();
        var staleSession = Await(stale);

        Assert.Equal(3, source.CurrentSize);
        Assert.Equal(0, slow.AsyncOpenedCount);
        source.Release(staleSession);
        Assert.True(staleSession.IsReleased);
        Assert.Equal(2, source.CurrentSize);
        var idle = Acquire(source, driver.Service);
        Assert.NotSame(current, idle);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The pool was not refilled.");
        Assert.Equal(3, source.CurrentSize);
        Assert.Equal(2, driver.AsyncOpenedCount);
        Assert.Equal(0, slow.AsyncOpenedCount);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;user=u;authenticator=externalbrowser")]
    [InlineData("account=a;user=u;authenticator=oauth_authorization_code")]
    [InlineData("account=a;user=u;password=p;authenticator=username_password_mfa")]
    [InlineData("account=a;user=u;password=p;authenticator= USERNAME_PASSWORD_MFA ;passcode=123456")]
    public async Task NoBackgroundSessionOpensForAnAuthenticatorWhoseLoginCanNeedTheUserAsync(string connectionString)
    {
        var options = SessionOptions.Load(DsnHandler.Instance, connectionString, NullLogger.Instance);
        var source = Source(minPoolSize: 3);
        var driver = new FakeDriver();

        var first = source.AcquireSession(_owner, driver.Service, options);
        var second = await source.AcquireSessionAsync(_owner, driver.Service, options, TestContext.Current.CancellationToken).ConfigureAwait(false);
        source.Release(first);
        Assert.Same(first, source.AcquireSession(_owner, driver.Service, options));

        Assert.NotSame(first, second);
        Assert.Equal(2, source.CurrentSize);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnAuthenticatorWhoseLoginNeedsNoUserStartsBackgroundSessions()
    {
        var options = SessionOptions.Load(DsnHandler.Instance, "account=a;user=u;password=p;authenticator=snowflake", NullLogger.Instance);
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();

        source.AcquireSession(_owner, driver.Service, options);

        Assert.Equal(2, source.CurrentSize);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience), "The background session did not open.");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoBackgroundSessionOpensWhenTheExpirationTimeoutIsZero()
    {
        var source = Source(minPoolSize: 2, expiration: TimeSpan.Zero);
        var driver = new FakeDriver();

        var session = Acquire(source, driver.Service);

        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(1, driver.OpenedCount);
        source.Release(session);
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(1, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearDoesNotStartBackgroundSessions()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience));

        source.Clear();

        Assert.Equal(1, source.CurrentSize);
        Assert.Equal(0, source.IdleCount);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASessionThatReturnsAfterClearDoesNotStartBackgroundSessions()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        var busy = Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience));
        source.Clear();

        source.Release(busy);

        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(2, driver.OpenedCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EvictionDoesNotStartBackgroundSessions()
    {
        var clock = new FakeClock();
        var source = Source(minPoolSize: 2, expiration: TimeSpan.FromMinutes(10), clock: clock);
        var driver = new FakeDriver();
        var first = Acquire(source, driver.Service);
        Assert.True(SpinWait.SpinUntil(() => source.IdleCount == 1, s_patience));
        source.Release(first);
        clock.Advance(TimeSpan.FromMinutes(10));

        source.EvictExpired();

        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(2, driver.OpenedCount);
        Assert.True(source.TryRetire());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ARetiredSourceStartsNoBackgroundSessions()
    {
        var source = Source(minPoolSize: 2);
        var driver = new FakeDriver();
        source.Retire();

        var session = Acquire(source, driver.Service);

        Assert.False(session.Counted);
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(1, driver.OpenedCount);
        source.Release(session);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearClosesIdleSessionsAndClosesBusyOnesWhenTheyReturn()
    {
        var source = Source();
        var driver = new FakeDriver();
        var idle = Acquire(source, driver.Service);
        var busy = Acquire(source, driver.Service);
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
        var before = Acquire(source, driver.Service);
        source.Release(before);
        source.Clear();

        var after = Acquire(source, driver.Service);

        Assert.NotSame(before, after);
        source.Release(after);
        Assert.True(after.IsIdle);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearWakesAWaiterWhenItFreesAnIdleSlot()
    {
        var source = Source(maxPoolSize: 1);
        var driver = new FakeDriver();
        var busy = Acquire(source, driver.Service);
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var idle = Acquire(source, driver.Service);
        var busy = Acquire(source, driver.Service);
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
        var held = Acquire(source, driver.Service);
        var asyncWaiter = acquireAsync ? AcquireAsync(source, driver.Service, CancellationToken.None) : null;
        var syncWaiter = acquireAsync ? null : OnThread(() => Acquire(source, driver.Service));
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

        var first = Acquire(source, driver.Service);
        var second = await AcquireAsync(source, driver.Service, CancellationToken.None).ConfigureAwait(false);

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
        var opening = OnThread(() => Acquire(source, driver.Service));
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
        var idle = Acquire(source, driver.Service);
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
        var slow = Acquire(source, driver.Service);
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

        var other = Await(OnThread(() => Acquire(source, driver.Service)));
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
        var session = Acquire(source, driver.Service);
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
        var held = Acquire(source, driver.Service);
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
        var waiter = OnThread(() => Acquire(source, driver.Service));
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
        var opening = OnThread(() => Acquire(source, slowDriver.Service));
        Assert.True(openStarted.Wait(s_patience));
        var driver = new FakeDriver();

        var other = Await(OnThread(() => Acquire(source, driver.Service)));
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
                    session = await AcquireAsync(source, driver.Service, cancellation.Token).ConfigureAwait(false);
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
                var session = Acquire(source, driver.Service);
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
        Assert.InRange(driver.PeakOpenCount, 1, Max);
        Assert.Equal(0, Volatile.Read(ref held));
        Assert.Equal(0, source.WaitingCount);
        Assert.InRange(source.CurrentSize, 0, Max);
        Assert.Equal(driver.OpenedCount - driver.FreedCount, source.CurrentSize);
        source.Retire();
        Assert.Equal(0, source.CurrentSize);
        Assert.Equal(driver.OpenedCount, driver.FreedCount);
    }

    private static Task ReleaseAsync(
        ReusingSessionSource source,
        PooledSession session,
        bool releaseAsync,
        CancellationToken cancellationToken)
    {
        if (releaseAsync)
            return source.ReleaseAsync(session, cancellationToken);

        source.Release(session);
        return Task.CompletedTask;
    }

    private static ReusingSessionSource Source(
        int maxPoolSize = 10,
        TimeSpan? waitTimeout = null,
        TimeSpan? expiration = null,
        FakeClock? clock = null,
        int minPoolSize = 0,
        ChangedSessionBehavior changedSession = ChangedSessionBehavior.Destroy) =>
        new(
            ConnectionPoolConfigParser.Default with
            {
                MaxPoolSize = maxPoolSize,
                MinPoolSize = minPoolSize,
                ChangedSession = changedSession,
                WaitingForIdleSessionTimeout = waitTimeout ?? s_patience,
                ExpirationTimeout = expiration ?? TimeSpan.FromHours(1),
            },
            (clock ?? new FakeClock()).Now);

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

    private static void WaitUntilReleased(params PooledSession[] sessions)
    {
        Assert.True(
            SpinWait.SpinUntil(() => sessions.All(session => session.IsReleased), s_patience),
            "A session was not closed.");
    }

    private static Task FinishedAsync(Task task, CancellationToken cancellationToken) =>
        FinishedAsync(task, s_patience, cancellationToken);

    private static async Task FinishedAsync(Task task, TimeSpan limit, CancellationToken cancellationToken)
    {
        Assert.Same(task, await Task.WhenAny(task, Task.Delay(limit, cancellationToken)).ConfigureAwait(false));
        await task.ConfigureAwait(false);
    }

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

    private PooledSession Acquire(ReusingSessionSource source, IDatabaseDriverService driver) =>
        source.AcquireSession(_owner, driver, _options);

    private Task<PooledSession> AcquireAsync(
        ReusingSessionSource source,
        IDatabaseDriverService driver,
        CancellationToken cancellationToken) =>
        source.AcquireSessionAsync(_owner, driver, _options, cancellationToken);

    private sealed class FakeDriver
    {
        private static int s_nextId;
        private int _opened;
        private int _openedAsync;
        private int _freed;
        private int _open;
        private int _peakOpen;

        internal FakeDriver()
        {
            Service = Substitute.For<IDatabaseDriverService>();
            Service.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(_ =>
            {
                CountOpen();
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
                CountFree();
                return new DatabaseReleaseResponse();
            });
            Service.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            {
                Interlocked.Increment(ref _openedAsync);
                CountOpen();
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
                CountFree();
                return Task.FromResult(new DatabaseReleaseResponse());
            });
        }

        internal IDatabaseDriverService Service { get; }

        internal int OpenedCount => Volatile.Read(ref _opened);

        internal int AsyncOpenedCount => Volatile.Read(ref _openedAsync);

        internal int FreedCount => Volatile.Read(ref _freed);

        internal int PeakOpenCount => Volatile.Read(ref _peakOpen);

        private void CountOpen()
        {
            Interlocked.Increment(ref _opened);
            InterlockedMax(ref _peakOpen, Interlocked.Increment(ref _open));
        }

        private void CountFree()
        {
            Interlocked.Increment(ref _freed);
            Interlocked.Decrement(ref _open);
        }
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
