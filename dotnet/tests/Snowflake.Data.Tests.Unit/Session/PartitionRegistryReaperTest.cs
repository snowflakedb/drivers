using System.Security;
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
public sealed class PartitionRegistryReaperTest
{
    private static readonly TimeSpan s_expiration = TimeSpan.FromMinutes(10);
    private static readonly TimeSpan s_patience = TimeSpan.FromSeconds(30);
    private static readonly AsyncLocal<string?> s_ambient = new();

    private readonly FakeClock _clock = new();
    private readonly List<ReusingSessionSource> _reusingSources = new();

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RotatingATokenLeavesNoPartitionAndNoSessionBehindOnceTheOldOnesExpire()
    {
        using var registry = Registry();
        var driver = Driver();
        using var closed = new CountdownEvent(5);
        driver.DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            closed.Signal();
            return Task.FromResult(new DatabaseReleaseResponse());
        });
        for (var rotation = 0; rotation < 5; rotation++)
        {
            using var token = Secret($"token-{rotation}");
            var partition = registry.GetOrCreate(PoolKeyFactory.From("account=a", null, null, token));
            partition.Release(partition.Acquire(driver, Options("account=a")));
            _clock.Advance(TimeSpan.FromMinutes(1));
        }

        Assert.Equal(5, registry.RegisteredKeyCount);
        Assert.Equal(5, registry.CurrentPoolSize());

        _clock.Advance(s_expiration);
        registry.Reap();

        Assert.Equal(0, registry.RegisteredKeyCount);
        Assert.Equal(0, registry.CurrentPoolSize());
        Assert.True(closed.Wait(s_patience), "The expired sessions were not closed.");
        driver.Received(5).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReapKeepsAPartitionThatWasUsedRecentlyOrStillHoldsASession()
    {
        using var registry = Registry();
        var driver = Driver();
        var busyPartition = registry.GetOrCreate(PoolKeyFactory.From("account=busy"));
        var busy = busyPartition.Acquire(driver, Options("account=busy"));
        var recentPartition = registry.GetOrCreate(PoolKeyFactory.From("account=recent"));
        recentPartition.Release(recentPartition.Acquire(driver, Options("account=recent")));
        _clock.Advance(s_expiration - TimeSpan.FromMinutes(1));
        recentPartition.Release(recentPartition.Acquire(driver, Options("account=recent")));
        _clock.Advance(TimeSpan.FromMinutes(2));

        registry.Reap();

        Assert.Equal(2, registry.RegisteredKeyCount);
        Assert.Same(busyPartition, registry.GetOrCreate(PoolKeyFactory.From("account=busy")));
        busyPartition.Release(busy);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReapClosesTheExpiredIdleSessionsOfAPartitionThatStaysRegistered()
    {
        using var registry = Registry();
        var driver = Driver();
        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=a"));
        var old = partition.Acquire(driver, Options("account=a"));
        partition.Release(old);
        _clock.Advance(s_expiration);
        var fresh = partition.Acquire(driver, Options("account=a"));
        Assert.NotSame(old, fresh);
        partition.Release(fresh);

        registry.Reap();

        Assert.Equal(1, registry.RegisteredKeyCount);
        Assert.Equal(1, partition.CurrentPoolSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionWithPoolingDisabledIsRemovedOnceNoSessionIsOutForItsExpirationTimeout()
    {
        using var registry = Registry();
        var driver = Driver();
        const string connectionString = "account=a;poolingEnabled=false;expirationTimeout=600";
        var partition = registry.GetOrCreate(PoolKeyFactory.From(connectionString));
        var session = partition.Acquire(driver, Options(connectionString));
        _clock.Advance(TimeSpan.FromHours(5));
        registry.Reap();
        Assert.Equal(1, registry.RegisteredKeyCount);
        partition.Release(session);
        _clock.Advance(s_expiration - TimeSpan.FromMinutes(1));
        registry.Reap();
        Assert.Equal(1, registry.RegisteredKeyCount);

        _clock.Advance(TimeSpan.FromMinutes(1));
        registry.Reap();

        Assert.Equal(0, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionWithAnInfiniteExpirationTimeoutIsRemovedAnHourAfterItsLastSessionLeft()
    {
        using var registry = Registry();
        var driver = Driver();
        const string connectionString = "account=a;expirationTimeout=-1";
        var partition = registry.GetOrCreate(PoolKeyFactory.From(connectionString));
        var session = partition.Acquire(driver, Options(connectionString));
        session.PreventPooling = true;
        partition.Release(session);
        _clock.Advance(TimeSpan.FromMinutes(59));
        registry.Reap();
        Assert.Equal(1, registry.RegisteredKeyCount);

        _clock.Advance(TimeSpan.FromMinutes(1));
        registry.Reap();

        Assert.Equal(0, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionTheCallerStillHoldsAfterTheReaperRemovedItActsOnThePartitionRegisteredForItsKey()
    {
        using var registry = Registry();
        var driver = Driver();
        var key = PoolKeyFactory.From("account=a");
        var held = registry.GetOrCreate(key);
#pragma warning disable CS0618
        var legacyView = new SnowflakeDbSessionPool(held);
#pragma warning restore CS0618
        _clock.Advance(s_expiration);
        registry.Reap();
        Assert.Equal(0, registry.RegisteredKeyCount);

        var session = held.Acquire(driver, Options("account=a"));

        var live = registry.GetOrCreate(key);
        Assert.NotSame(held, live);
        Assert.Same(live, session.Partition);
        Assert.Equal(1, held.CurrentPoolSize);
        Assert.Equal(1, legacyView.GetCurrentPoolSize());
        session.Partition.Release(session);
        Assert.True(session.IsIdle);
        held.Clear();
        Assert.True(session.IsReleased);
        Assert.Equal(0, live.CurrentPoolSize);
        live.Release(live.Acquire(driver, Options("account=a")));
        legacyView.ClearPool();
        Assert.Equal(0, live.CurrentPoolSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionTheCallerStillHoldsAfterTheReaperRemovedItReportsNoSessionAndClearsNothingWhileNoPartitionIsRegistered()
    {
        using var registry = Registry();
        var driver = Driver();
        var key = PoolKeyFactory.From("account=a");
        var held = registry.GetOrCreate(key);
        _clock.Advance(s_expiration);
        registry.Reap();

        held.Clear();

        Assert.Equal(0, held.CurrentPoolSize);
        Assert.Equal(0, registry.RegisteredKeyCount);
        driver.DidNotReceive().DatabaseNew(Arg.Any<DatabaseNewRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionTheReaperRetiredWhileTheRegistryStillReturnsItReportsNoSessionAndClearsNothing()
    {
        using var registry = Registry();
        var key = PoolKeyFactory.From("account=a");
        var partition = registry.GetOrCreate(key);
        _clock.Advance(s_expiration);
        Assert.True(partition.TryRetire());

        partition.Clear();

        Assert.Same(partition, registry.Find(key));
        Assert.Equal(0, partition.CurrentPoolSize);
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ALookupThatRacesTheReaperDoesNotLetOneKeyGoAboveMaxPoolSizeAsync(bool acquireAsync)
    {
        using var registry = Registry();
        var driver = Driver();
        const string connectionString = "account=a;maxPoolSize=2";
        var key = PoolKeyFactory.From(connectionString);
        var lookedUpBeforeTheReap = registry.GetOrCreate(key);
        _clock.Advance(s_expiration);
        registry.Reap();

        var first = acquireAsync
            ? await lookedUpBeforeTheReap.AcquireAsync(driver, Options(connectionString), CancellationToken.None).ConfigureAwait(false)
            : lookedUpBeforeTheReap.Acquire(driver, Options(connectionString));
        var live = registry.GetOrCreate(key);
        var second = live.Acquire(driver, Options(connectionString));
        var third = Task.Factory.StartNew(() => live.Acquire(driver, Options(connectionString)), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        Assert.Same(live, first.Partition);
        Assert.Equal(2, registry.CurrentPoolSize());
        var liveSource = _reusingSources[_reusingSources.Count - 1];
        Assert.True(SpinWait.SpinUntil(() => liveSource.WaitingCount == 1, s_patience), "The third caller did not wait.");
        live.Release(first);
        Assert.Same(third, await Task.WhenAny(third, Task.Delay(s_patience, TestContext.Current.CancellationToken)).ConfigureAwait(false));
        Assert.Same(first, await third.ConfigureAwait(false));
        live.Release(second);
        Assert.Equal(2, driver.ReceivedCalls().Count(call => call.GetMethodInfo().Name is nameof(IDatabaseDriverService.DatabaseNew) or nameof(IDatabaseDriverService.DatabaseNewAsync)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearAllLeavesAPartitionTheCallerHoldsCutOffFromTheOneRegisteredLater()
    {
        using var registry = Registry();
        var driver = Driver();
        var key = PoolKeyFactory.From("account=a");
        var held = registry.GetOrCreate(key);

        registry.ClearAll();
        var live = registry.GetOrCreate(key);
        live.Release(live.Acquire(driver, Options("account=a")));

        Assert.Equal(0, held.CurrentPoolSize);
        held.Clear();
        Assert.Equal(1, live.CurrentPoolSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailureWhileReapingOnePartitionDoesNotStopTheOthersFromBeingReaped()
    {
        var failing = Substitute.For<ISessionSource>();
        failing.When(source => source.EvictExpired()).Do(_ => throw new InvalidOperationException("evict"));
        using var registry = new SnowflakeDbConnectionPool.PartitionRegistry(
            ConnectionPoolConfigParser.Instance,
            (key, config) => key.ConnectionString.Contains("failing") ? failing : Factory(key, config));
        registry.GetOrCreate(PoolKeyFactory.From("account=failing"));
        registry.GetOrCreate(PoolKeyFactory.From("account=a"));
        registry.GetOrCreate(PoolKeyFactory.From("account=b"));
        _clock.Advance(s_expiration);

        registry.Reap();

        Assert.Equal(1, registry.RegisteredKeyCount);
        Assert.NotNull(registry.Find(PoolKeyFactory.From("account=failing")));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionThatClearAllDetachedOpensNoBackgroundSessionAndKeepsNothing()
    {
        const string ConnectionString = "account=a;minPoolSize=3";
        var driver = Driver();
        using var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var detached = registry.GetOrCreate(PoolKeyFactory.From(ConnectionString));
        registry.ClearAll();

        var session = detached.Acquire(driver, Options(ConnectionString));
        detached.Release(session);

        Assert.Equal(0, detached.CurrentPoolSize);
        Assert.Equal(0, registry.RegisteredKeyCount);
        driver.Received(1).DatabaseNew(Arg.Any<DatabaseNewRequest>());
        driver.DidNotReceive().DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>());
        driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AReaperIntervalReapsOnItsOwn()
    {
        var driver = Driver();
        using var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, Factory, TimeSpan.FromMilliseconds(20));
        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=a"));
        partition.Release(partition.Acquire(driver, Options("account=a")));

        _clock.Advance(s_expiration);

        Assert.True(SpinWait.SpinUntil(() => registry.RegisteredKeyCount == 0, s_patience));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheReaperDoesNotRunWithTheAsyncLocalValuesOfTheCallerThatCreatedTheRegistry()
    {
        var seen = new TaskCompletionSource<string?>(TaskCreationOptions.RunContinuationsAsynchronously);
        var source = Substitute.For<ISessionSource>();
        source.When(observed => observed.EvictExpired()).Do(_ => seen.TrySetResult(s_ambient.Value));
        s_ambient.Value = "creator";
        try
        {
            using var registry = new SnowflakeDbConnectionPool.PartitionRegistry(
                ConnectionPoolConfigParser.Instance,
                (_, _) => source,
                TimeSpan.FromMilliseconds(20));
            registry.GetOrCreate(PoolKeyFactory.From("account=a"));

            Assert.True(seen.Task.Wait(s_patience), "The reaper did not run.");
            Assert.Null(seen.Task.Result);
        }
        finally
        {
            s_ambient.Value = null;
        }
    }

    private static SessionOptions Options(string connectionString) =>
        SessionOptions.Load(DsnHandler.Instance, connectionString, NullLogger.Instance);

    private static SecureString Secret(string value)
    {
        var secret = new SecureString();
        foreach (var c in value)
            secret.AppendChar(c);

        return secret;
    }

    private static IDatabaseDriverService Driver()
    {
        var driver = Substitute.For<IDatabaseDriverService>();
        var next = 0;
        driver.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(_ =>
            new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = Interlocked.Increment(ref next), Magic = 1 } });
        driver.DatabaseInit(Arg.Any<DatabaseInitRequest>()).Returns(new DatabaseInitResponse());
        driver.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(_ =>
            new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = Interlocked.Increment(ref next), Magic = 2 } });
        driver.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(new ConnectionSetOptionsResponse());
        driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(new ConnectionInitResponse());
        driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse());
        driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
        driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(new ConnectionReleaseResponse());
        driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(new DatabaseReleaseResponse());
        driver.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = Interlocked.Increment(ref next), Magic = 1 } });
        driver.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseInitResponse());
        driver.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
            new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = Interlocked.Increment(ref next), Magic = 2 } });
        driver.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionSetOptionsResponse());
        driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionInitResponse());
        driver.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionGetInfoResponse());
        driver.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionCloseResponse());
        driver.ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionReleaseResponse());
        driver.DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseReleaseResponse());
        return driver;
    }

    private SnowflakeDbConnectionPool.PartitionRegistry Registry() => new(ConnectionPoolConfigParser.Instance, Factory);

    private ISessionSource Factory(PoolKey key, ConnectionPoolConfig config)
    {
        if (!config.PoolingEnabled)
            return new NoReuseSessionSource(config, _clock.Now);

        var expiration = config.ExpirationTimeout == ConnectionPoolConfigParser.Default.ExpirationTimeout
            ? s_expiration
            : config.ExpirationTimeout;
        var source = new ReusingSessionSource(config with { ExpirationTimeout = expiration, MinPoolSize = 0 }, _clock.Now);
        lock (_reusingSources)
            _reusingSources.Add(source);

        return source;
    }
}
