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
public sealed class SessionSourceTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TheRegistryAsksTheFactoryForASourceOncePerNewPartition()
    {
        var created = new List<(PoolKey Key, ConnectionPoolConfig Config)>();
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, (key, config) =>
        {
            created.Add((key, config));
            return Substitute.For<ISessionSource>();
        });
        var keyA = PoolKeyFactory.From("account=a;maxPoolSize=5");
        var keyB = PoolKeyFactory.From("account=b");

        var first = registry.GetOrCreate(keyA);
        var again = registry.GetOrCreate(keyA);
        registry.GetOrCreate(keyB);

        Assert.Same(first, again);
        Assert.Equal(2, created.Count);
        Assert.Equal(keyA, created[0].Key);
        Assert.Equal(5, created[0].Config.MaxPoolSize);
        Assert.Equal(keyB, created[1].Key);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedConfigParseNeverAsksTheFactoryForASource()
    {
        var calls = 0;
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, (_, _) =>
        {
            calls++;
            return Substitute.For<ISessionSource>();
        });

        var thrown = Assert.Throws<SnowflakeDriverException>(
            () => registry.GetOrCreate(PoolKeyFactory.From("account=a;minPoolSize=20;maxPoolSize=5")));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, thrown.Error);
        Assert.Equal(0, calls);
        Assert.Equal(0, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentFirstLookupsOfOneKeyAskTheFactoryForOneSource()
    {
        const int Lookups = 4;
        var calls = 0;
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, (_, _) =>
        {
            Interlocked.Increment(ref calls);
            return Substitute.For<ISessionSource>();
        });
        var key = PoolKeyFactory.From("account=a");
        using var allMissed = new Barrier(Lookups);
        var found = new SnowflakeDbConnectionPool[Lookups];
        var threads = Enumerable.Range(0, Lookups).Select(index => new Thread(() =>
            found[index] = registry.GetOrCreate(key, () =>
            {
                Assert.True(allMissed.SignalAndWait(TimeSpan.FromSeconds(10)));
                return ConnectionPoolConfigParser.Default;
            }))).ToArray();

        foreach (var thread in threads)
            thread.Start();
        foreach (var thread in threads)
            Assert.True(thread.Join(TimeSpan.FromSeconds(10)));

        Assert.Equal(1, calls);
        Assert.All(found, partition => Assert.Same(found[0], partition));
        Assert.Same(found[0], registry.GetOrCreate(key));
        Assert.Equal(1, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFactoryThatThrowsRegistersNothingAndTheNextLookupAsksAgain()
    {
        var failure = new InvalidOperationException("factory");
        var calls = 0;
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, (_, _) =>
        {
            if (++calls == 1)
                throw failure;

            return Substitute.For<ISessionSource>();
        });
        var key = PoolKeyFactory.From("account=a");

        var thrown = Assert.Throws<InvalidOperationException>(() => registry.GetOrCreate(key));

        Assert.Same(failure, thrown);
        Assert.Equal(0, registry.RegisteredKeyCount);
        var partition = registry.GetOrCreate(key);
        Assert.Equal(2, calls);
        Assert.Same(partition, registry.GetOrCreate(key));
        Assert.Equal(1, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionRejectsASourceThatAnotherPartitionUses()
    {
        var shared = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance, (_, _) => shared);
        var first = registry.GetOrCreate(PoolKeyFactory.From("account=a"));

        var thrown = Assert.Throws<ArgumentException>(() => registry.GetOrCreate(PoolKeyFactory.From("account=b")));

        Assert.Equal("owner", thrown.ParamName);
        Assert.StartsWith("A session source serves exactly one partition", thrown.Message, StringComparison.Ordinal);
        Assert.Equal(1, registry.RegisteredKeyCount);
        Assert.Same(first, registry.GetOrCreate(PoolKeyFactory.From("account=a")));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionBindsItselfToItsSourceWhenItIsCreated()
    {
        var source = Substitute.For<ISessionSource>();

        var partition = new SnowflakeDbConnectionPool(PoolKeyFactory.From("account=a"), ConnectionPoolConfigParser.Default, source);

        source.Received(1).Bind(partition);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASourceAcceptsItsOwnPartitionAgainAndRejectsANullOne()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var owner = Substitute.For<ISnowflakeDbConnectionPoolPartition>();

        source.Bind(owner);
        source.Bind(owner);
        var thrown = Assert.Throws<ArgumentNullException>(() => source.Bind(null!));

        Assert.Equal("owner", thrown.ParamName);
        Assert.Throws<ArgumentException>(() => source.Bind(Substitute.For<ISnowflakeDbConnectionPoolPartition>()));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentBindsOfDifferentPartitionsBindExactlyOne()
    {
        const int Binders = 4;
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var owners = Enumerable.Range(0, Binders).Select(_ => Substitute.For<ISnowflakeDbConnectionPoolPartition>()).ToArray();
        using var ready = new Barrier(Binders);
        var failures = new Exception?[Binders];
        var threads = Enumerable.Range(0, Binders).Select(index => new Thread(() =>
        {
            Assert.True(ready.SignalAndWait(TimeSpan.FromSeconds(10)));
            failures[index] = Record.Exception(() => source.Bind(owners[index]));
        })).ToArray();

        foreach (var thread in threads)
            thread.Start();
        foreach (var thread in threads)
            Assert.True(thread.Join(TimeSpan.FromSeconds(10)));

        var winner = Assert.Single(Enumerable.Range(0, Binders), index => failures[index] is null);
        Assert.All(failures.Where(failure => failure is not null), failure => Assert.IsType<ArgumentException>(failure));
        source.Bind(owners[winner]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ARegistryRejectsANullConfigParser()
    {
        var thrown = Assert.Throws<ArgumentNullException>(
            () => new SnowflakeDbConnectionPool.PartitionRegistry(null!, (_, _) => Substitute.For<ISessionSource>()));

        Assert.Equal("configParser", thrown.ParamName);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ARegistryWithoutAFactoryOpensANewSessionOnEveryAcquire()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=a"));
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });

        var first = partition.Acquire(driver, Options("account=a"));
        Assert.Equal(1, partition.CurrentPoolSize);
        partition.Release(first);
        var second = partition.Acquire(driver, Options("account=a"));
        partition.Release(second);

        Assert.NotSame(first, second);
        Assert.Same(partition, first.Partition);
        Assert.Same(partition, second.Partition);
        Assert.Equal(0, partition.CurrentPoolSize);
        driver.Received(2).DatabaseNew(Arg.Any<DatabaseNewRequest>());
        driver.Received(2).ConnectionInit(Arg.Any<ConnectionInitRequest>());
        driver.Received(2).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionTakesItsSizeAndClearFromItsSource()
    {
        var source = Substitute.For<ISessionSource>();
        source.CurrentSize.Returns(7);
        var partition = new SnowflakeDbConnectionPool(PoolKeyFactory.From("account=a"), ConnectionPoolConfigParser.Default, source);

        partition.Clear();

        Assert.Equal(7, partition.CurrentPoolSize);
        source.Received(1).Clear();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void APartitionHandsItselfAndTheSessionToItsSource()
    {
        var source = Substitute.For<ISessionSource>();
        var partition = new SnowflakeDbConnectionPool(PoolKeyFactory.From("account=a"), ConnectionPoolConfigParser.Default, source);
        var driver = Substitute.For<IDatabaseDriverService>();
        var options = Options("account=a");
        var session = new PooledSession(partition, driver, new DatabaseHandle(), new ConnectionHandle(), DateTimeOffset.UtcNow, counted: true);
        source.Acquire(partition, driver, options).Returns(session);

        var acquired = partition.Acquire(driver, options);
        partition.Release(acquired);

        Assert.Same(session, acquired);
        source.Received(1).Release(session);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task APartitionPassesTheTokenToItsSourceAsync()
    {
        var source = Substitute.For<ISessionSource>();
        var partition = new SnowflakeDbConnectionPool(PoolKeyFactory.From("account=a"), ConnectionPoolConfigParser.Default, source);
        var driver = Substitute.For<IDatabaseDriverService>();
        var options = Options("account=a");
        using var cancellation = new CancellationTokenSource();
        var session = new PooledSession(partition, driver, new DatabaseHandle(), new ConnectionHandle(), DateTimeOffset.UtcNow, counted: true);
        source.AcquireAsync(partition, driver, options, cancellation.Token).Returns(session);

        var acquired = await partition.AcquireAsync(driver, options, cancellation.Token).ConfigureAwait(false);

        Assert.Same(session, acquired);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true, 1)]
    [InlineData(false, 0)]
    public void ASessionIsCountedOnlyWhenPoolingIsEnabled(bool poolingEnabled, int expectedSize)
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default with { PoolingEnabled = poolingEnabled });
        var owner = Substitute.For<ISnowflakeDbConnectionPoolPartition>();
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });

        var session = source.Acquire(owner, driver, Options("account=a"));

        Assert.Equal(poolingEnabled, session.Counted);
        Assert.Same(owner, session.Partition);
        Assert.Equal(expectedSize, source.CurrentSize);
        source.Release(session);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASecondReleaseOfTheSameSessionClosesItOnce()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        var session = source.Acquire(Substitute.For<ISnowflakeDbConnectionPoolPartition>(), driver, Options("account=a"));

        source.Release(session);
        source.Release(session);

        Assert.Equal(0, source.CurrentSize);
        driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
        driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AsyncAcquireCountsTheSessionAndReleaseDropsItAsync()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });

        var session = await source.AcquireAsync(
            Substitute.For<ISnowflakeDbConnectionPoolPartition>(),
            driver,
            Options("account=a"),
            CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(1, source.CurrentSize);
        source.Release(session);
        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AsyncReleaseClosesTheSessionWithAsyncCallsAndDropsItFromTheCountAsync()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        var session = source.Acquire(Substitute.For<ISnowflakeDbConnectionPoolPartition>(), driver, Options("account=a"));
        using var cancellation = new CancellationTokenSource();

        await source.ReleaseAsync(session, cancellation.Token).ConfigureAwait(false);
        await source.ReleaseAsync(session, cancellation.Token).ConfigureAwait(false);

        Assert.Equal(0, source.CurrentSize);
        await driver.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), cancellation.Token).ConfigureAwait(false);
        await driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        await driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
        driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailedAsyncReleaseStillReleasesTheHandlesAndDropsTheSessionFromTheCountAsync()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        var session = source.Acquire(Substitute.For<ISnowflakeDbConnectionPoolPartition>(), driver, Options("account=a"));
        var failure = new InvalidOperationException("close");
        driver.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionCloseResponse>(failure));

        var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => source.ReleaseAsync(session, CancellationToken.None)).ConfigureAwait(false);

        Assert.Same(failure, thrown);
        Assert.Equal(0, source.CurrentSize);
        await driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedReleaseStillDropsTheSessionFromTheCountAndRethrows()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        var session = source.Acquire(Substitute.For<ISnowflakeDbConnectionPoolPartition>(), driver, Options("account=a"));
        var failure = new InvalidOperationException("close");
        driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw failure);

        var thrown = Assert.Throws<InvalidOperationException>(() => source.Release(session));

        Assert.Same(failure, thrown);
        Assert.Equal(0, source.CurrentSize);
        driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
        driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedAcquireLeavesTheCountAtZero()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ => throw new InvalidOperationException("init"));

        Assert.Throws<InvalidOperationException>(() =>
            source.Acquire(Substitute.For<ISnowflakeDbConnectionPoolPartition>(), driver, Options("account=a")));

        Assert.Equal(0, source.CurrentSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailedAsyncAcquireLeavesTheCountAtZeroAsync()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        var failure = new InvalidOperationException("init");
        driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionInitResponse>(failure));

        var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => source.AcquireAsync(
            Substitute.For<ISnowflakeDbConnectionPoolPartition>(),
            driver,
            Options("account=a"),
            CancellationToken.None)).ConfigureAwait(false);

        Assert.Same(failure, thrown);
        Assert.Equal(0, source.CurrentSize);
        await driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
        await driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ACancelledAsyncAcquireLeavesTheCountAtZeroAsync()
    {
        var source = new NoReuseSessionSource(ConnectionPoolConfigParser.Default);
        var driver = DriverReturning(new DatabaseHandle { Id = 1, Magic = 1 }, new ConnectionHandle { Id = 2, Magic = 2 });
        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();
        driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>())
            .Returns(call => Task.FromException<ConnectionInitResponse>(new OperationCanceledException(call.Arg<CancellationToken>())));

        var thrown = await Assert.ThrowsAsync<OperationCanceledException>(() => source.AcquireAsync(
            Substitute.For<ISnowflakeDbConnectionPoolPartition>(),
            driver,
            Options("account=a"),
            cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(cancellation.Token, thrown.CancellationToken);
        Assert.Equal(0, source.CurrentSize);
        await driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Is<CancellationToken>(token => !token.CanBeCanceled)).ConfigureAwait(false);
    }

    private static SessionOptions Options(string connectionString) =>
        SessionOptions.Load(DsnHandler.Instance, connectionString, NullLogger.Instance);

    private static IDatabaseDriverService DriverReturning(DatabaseHandle db, ConnectionHandle conn)
    {
        var driver = Substitute.For<IDatabaseDriverService>();
        driver.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(new DatabaseNewResponse { DbHandle = db });
        driver.DatabaseInit(Arg.Any<DatabaseInitRequest>()).Returns(new DatabaseInitResponse());
        driver.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(new ConnectionNewResponse { ConnHandle = conn });
        driver.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(new ConnectionSetOptionsResponse());
        driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(new ConnectionInitResponse());
        driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
        driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(new ConnectionReleaseResponse());
        driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(new DatabaseReleaseResponse());
        driver.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseNewResponse { DbHandle = db });
        driver.DatabaseInitAsync(Arg.Any<DatabaseInitRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseInitResponse());
        driver.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionNewResponse { ConnHandle = conn });
        driver.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionSetOptionsResponse());
        driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionInitResponse());
        return driver;
    }
}
