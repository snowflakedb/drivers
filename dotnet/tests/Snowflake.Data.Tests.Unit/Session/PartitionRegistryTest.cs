using System.Security;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Session;

[Trait("Category", "Unit")]
public sealed class PartitionRegistryTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SameKeyReturnsTheSamePartition()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var first = registry.GetOrCreate(PoolKeyFactory.From("account=same"));
        var second = registry.GetOrCreate(PoolKeyFactory.From("account=same"));
        var replaced = registry.GetOrCreate(
            PoolKeyFactory.From("account=same"),
            ConnectionPoolConfigParser.Default with { MaxPoolSize = 9 });

        Assert.Same(first, second);
        Assert.Same(first, replaced);
        Assert.Equal(ConnectionPoolConfigParser.Default.MaxPoolSize, replaced.MaxPoolSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DifferentConnectionStringsReturnDifferentPartitions()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);

        var lower = registry.GetOrCreate(PoolKeyFactory.From("account=one"));
        var other = registry.GetOrCreate(PoolKeyFactory.From("account=two"));
        var upper = registry.GetOrCreate(PoolKeyFactory.From("Account=one"));

        Assert.NotSame(lower, other);
        Assert.NotSame(lower, upper);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SecretsSelectThePartition()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        const string connectionString = "account=secrets";
        using var alpha = TestSecureString.From("alpha");
        using var alphaAgain = TestSecureString.From("alpha");
        using var beta = TestSecureString.From("beta");
        using var empty = new SecureString();

        var absent = registry.GetOrCreate(PoolKeyFactory.From(connectionString));
        var nullSecrets = registry.GetOrCreate(PoolKeyFactory.From(connectionString, null, null, null));
        var emptySecrets = registry.GetOrCreate(PoolKeyFactory.From(connectionString, empty, empty, empty));
        var withAlpha = registry.GetOrCreate(PoolKeyFactory.From(connectionString, alpha));
        var withAlphaAgain = registry.GetOrCreate(PoolKeyFactory.From(connectionString, alphaAgain));
        var withBeta = registry.GetOrCreate(PoolKeyFactory.From(connectionString, beta));
        var alphaAsToken = registry.GetOrCreate(PoolKeyFactory.From(connectionString, token: alpha));

        Assert.Same(absent, nullSecrets);
        Assert.Same(absent, emptySecrets);
        Assert.Same(withAlpha, withAlphaAgain);
        Assert.NotSame(absent, withAlpha);
        Assert.NotSame(withAlpha, withBeta);
        Assert.NotSame(withAlpha, alphaAsToken);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyRegistrySumsToZeroAndAggregateReturnsTheDefault()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);

        Assert.Equal(0, registry.CurrentPoolSize());
        Assert.Equal(ConnectionPoolConfigParser.Default.MaxPoolSize, registry.UniformMaxPoolSize());
        Assert.Equal(
            PoolTimeout.ToWholeSeconds(ConnectionPoolConfigParser.Default.ExpirationTimeout, mapInfiniteToMinusOne: true),
            registry.UniformTimeoutSeconds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InjectedParserSuppliesNewPartitionsAndEmptyRegistryAggregates()
    {
        var parser = Substitute.For<IConnectionPoolConfigParser>();
        parser.Config.Returns(ConnectionPoolConfigParser.Default with { MaxPoolSize = 7, ExpirationTimeout = TimeSpan.FromSeconds(90) });
        parser.Parse(Arg.Any<string>()).Returns(ConnectionPoolConfigParser.Default with { MaxPoolSize = 3 });
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(parser);

        var emptyMaxPoolSize = registry.UniformMaxPoolSize();
        var emptyTimeout = registry.UniformTimeoutSeconds();
        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=a"));

        Assert.Equal(7, emptyMaxPoolSize);
        Assert.Equal(90, emptyTimeout);
        Assert.Equal(3, partition.MaxPoolSize);
        parser.Received(1).Parse(Arg.Any<string>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UniformReturnsTheSharedValue()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        registry.GetOrCreate(PoolKeyFactory.From("account=a"), ConnectionPoolConfigParser.Default with { MaxPoolSize = 4 });
        registry.GetOrCreate(PoolKeyFactory.From("account=b"), ConnectionPoolConfigParser.Default with { MaxPoolSize = 4 });

        Assert.Equal(4, registry.UniformMaxPoolSize());

        var timeouts = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        timeouts.GetOrCreate(
            PoolKeyFactory.From("account=t1"),
            ConnectionPoolConfigParser.Default with { ExpirationTimeout = TimeSpan.FromSeconds(60) });
        timeouts.GetOrCreate(
            PoolKeyFactory.From("account=t2"),
            ConnectionPoolConfigParser.Default with { ExpirationTimeout = TimeSpan.FromSeconds(60.9) });

        Assert.Equal(60, timeouts.UniformTimeoutSeconds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DifferingValuesThrowSnowflakeDriverException()
    {
        var sizes = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        sizes.GetOrCreate(PoolKeyFactory.From("account=s1"), ConnectionPoolConfigParser.Default with { MaxPoolSize = 3 });
        sizes.GetOrCreate(PoolKeyFactory.From("account=s2"), ConnectionPoolConfigParser.Default with { MaxPoolSize = 8 });

        var sizeException = Assert.Throws<SnowflakeDriverException>(() => sizes.UniformMaxPoolSize());
        Assert.Equal(SFError.INCONSISTENT_RESULT_ERROR, sizeException.Error);
        Assert.Equal("Multiple pools have different Max Pool Size values", Assert.Single(sizeException.Args));

        var timeouts = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        timeouts.GetOrCreate(
            PoolKeyFactory.From("account=e1"),
            ConnectionPoolConfigParser.Default with { ExpirationTimeout = TimeSpan.FromSeconds(60) });
        timeouts.GetOrCreate(
            PoolKeyFactory.From("account=e2"),
            ConnectionPoolConfigParser.Default with { ExpirationTimeout = TimeSpan.FromSeconds(61) });

        var timeoutException = Assert.Throws<SnowflakeDriverException>(() => timeouts.UniformTimeoutSeconds());
        Assert.Equal(SFError.INCONSISTENT_RESULT_ERROR, timeoutException.Error);
        Assert.Equal("Multiple pools have different Timeout values", Assert.Single(timeoutException.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearAllDetachesThePartitionAndClearDoesNot()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var key = PoolKeyFactory.From("account=clear");
        var first = registry.GetOrCreate(key);
        first.Clear();
        Assert.Same(first, registry.GetOrCreate(key));

        registry.ClearAll();
        var second = registry.GetOrCreate(key);

        Assert.NotSame(first, second);
        Assert.Equal(0, registry.CurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearAllRetiresTheSourceOfADetachedPartitionAndClearDoesNot()
    {
        var sources = new List<ISessionSource>();
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(
            ConnectionPoolConfigParser.Instance,
            (_, _) =>
            {
                var source = Substitute.For<ISessionSource>();
                sources.Add(source);
                return source;
            });
        var key = PoolKeyFactory.From("account=retire");
        registry.GetOrCreate(key).Clear();
        var detached = Assert.Single(sources);
        detached.DidNotReceive().Retire();

        registry.ClearAll();
        registry.GetOrCreate(key);

        detached.Received(1).Retire();
        Assert.Equal(2, sources.Count);
        sources[1].DidNotReceive().Retire();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParsedPoolSettingsAreStoredOnThePartition()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);

        var partition = registry.GetOrCreate(PoolKeyFactory.From("account=acct;maxPoolSize=5;expirationTimeout=90"));

        Assert.Equal(5, partition.MaxPoolSize);
        Assert.Equal(TimeSpan.FromSeconds(90), partition.ExpirationTimeout);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParsedValuesDriveTheAggregate()
    {
        var sizes = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        sizes.GetOrCreate(PoolKeyFactory.From("account=one;maxPoolSize=4"));
        sizes.GetOrCreate(PoolKeyFactory.From("account=two;maxPoolSize=4"));
        Assert.Equal(4, sizes.UniformMaxPoolSize());

        sizes.GetOrCreate(PoolKeyFactory.From("account=three;maxPoolSize=9"));
        var sizeException = Assert.Throws<SnowflakeDriverException>(() => sizes.UniformMaxPoolSize());
        Assert.Equal(SFError.INCONSISTENT_RESULT_ERROR, sizeException.Error);
        Assert.Equal("Multiple pools have different Max Pool Size values", Assert.Single(sizeException.Args));

        var timeouts = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        timeouts.GetOrCreate(PoolKeyFactory.From("account=t1;expirationTimeout=60"));
        timeouts.GetOrCreate(PoolKeyFactory.From("account=t2;expirationTimeout=60s"));
        Assert.Equal(60, timeouts.UniformTimeoutSeconds());

        timeouts.GetOrCreate(PoolKeyFactory.From("account=t3;expirationTimeout=61"));
        var timeoutException = Assert.Throws<SnowflakeDriverException>(() => timeouts.UniformTimeoutSeconds());
        Assert.Equal(SFError.INCONSISTENT_RESULT_ERROR, timeoutException.Error);
        Assert.Equal("Multiple pools have different Timeout values", Assert.Single(timeoutException.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedParseIsNotCached()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var key = PoolKeyFactory.From("account=acct;maxPoolSize=nope");

        var first = Assert.Throws<SnowflakeDriverException>(() => registry.GetOrCreate(key));
        var second = Assert.Throws<SnowflakeDriverException>(() => registry.GetOrCreate(key));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, first.Error);
        Assert.Equal(SFError.INVALID_CONNECTION_STRING, second.Error);
        Assert.NotSame(first, second);
        Assert.Equal(0, registry.CurrentPoolSize());
        Assert.Equal(0, registry.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ACreationInProgressDoesNotBlockOtherLookupsOrClearAll()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var slowKey = PoolKeyFactory.From("account=slow");
        var existingKey = PoolKeyFactory.From("account=existing");
        var existing = registry.GetOrCreate(existingKey);
        var patience = TimeSpan.FromSeconds(30);
        using var entered = new ManualResetEventSlim(false);
        using var release = new ManualResetEventSlim(false);
        var slow = Task.Factory.StartNew(
            () => registry.GetOrCreate(slowKey, () =>
            {
                entered.Set();
                Assert.True(release.Wait(patience));
                return ConnectionPoolConfigParser.Default;
            }),
            CancellationToken.None,
            TaskCreationOptions.LongRunning,
            TaskScheduler.Default);
        Assert.True(entered.Wait(patience));

        var other = Task.Factory.StartNew(() => registry.GetOrCreate(PoolKeyFactory.From("account=other")), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        var clear = Task.Factory.StartNew(registry.ClearAll, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        var finished = Task.WaitAll([other, clear], patience);
        release.Set();

        Assert.True(finished);
        Assert.True(slow.Wait(patience));
        Assert.NotSame(existing, registry.GetOrCreate(existingKey));
        Assert.Same(slow.Result, registry.GetOrCreate(slowKey));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentLookupOfOneKeyCreatesOnePartition()
    {
        var registry = new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance);
        var key = PoolKeyFactory.From("account=concurrent");
        const int count = 10;
        var found = new SnowflakeDbConnectionPool[count];
        using var start = new Barrier(count + 1);
        var threads = new Thread[count];
        for (var index = 0; index < count; index++)
        {
            var captured = index;
            threads[captured] = new Thread(() =>
            {
                start.SignalAndWait();
                found[captured] = registry.GetOrCreate(key);
            });
            threads[captured].Start();
        }

        start.SignalAndWait();
        foreach (var thread in threads)
            thread.Join();

        foreach (var partition in found)
            Assert.Same(found[0], partition);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ToStringOmitsTheConnectionStringAndSecrets()
    {
        using var secret = TestSecureString.From("secure-value");
        var key = PoolKeyFactory.From("password=embedded-secret", secret);

        Assert.Equal(nameof(PoolKey), key.ToString());
        Assert.DoesNotContain("embedded-secret", key.ToString(), StringComparison.Ordinal);
        Assert.DoesNotContain("secure-value", key.ToString(), StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullConnectionStringThrowsArgumentNullException()
    {
        var exception = Assert.Throws<ArgumentNullException>(() => PoolKeyFactory.From(null!));

        Assert.Equal("connectionString", exception.ParamName);
    }
}
