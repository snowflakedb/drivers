using Google.Protobuf;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Session;

[Collection(SnowflakeDbConnectionPoolStaticsCollection.Name)]
[Trait("Category", "Unit")]
public sealed class SnowflakeDbConnectionPoolStaticsTest : IDisposable
{
    public SnowflakeDbConnectionPoolStaticsTest() => SnowflakeDbConnectionPool.ClearAllPools();

    public void Dispose() => SnowflakeDbConnectionPool.ClearAllPools();

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GetPoolingStaysTrueWhenPartitionDisablesPooling()
    {
        SnowflakeDbConnectionPool.Default.GetOrCreate(
            PoolKeyFactory.From("account=pooling-off"),
            ConnectionPoolConfigParser.Default with { PoolingEnabled = false });

        Assert.False(SnowflakeDbConnectionPool.GetPooling("account=pooling-off"));
        Assert.True(SnowflakeDbConnectionPool.GetPooling());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyRegistryReportsDefaultMaxPoolSizeTimeoutAndZeroCurrentSize()
    {
        Assert.Equal(ConnectionPoolConfigParser.Default.MaxPoolSize, SnowflakeDbConnectionPool.GetMaxPoolSize());
        Assert.Equal(
            PoolTimeout.ToWholeSeconds(ConnectionPoolConfigParser.Default.ExpirationTimeout, mapInfiniteToMinusOne: true),
            SnowflakeDbConnectionPool.GetTimeout());
        Assert.Equal(0, SnowflakeDbConnectionPool.GetCurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PerKeyStaticsForwardToPartitionOnDefaultRegistry()
    {
        const string connectionString = "account=forward";
        using var password = TestSecureString.From("alpha");
        var config = new ConnectionPoolConfig(
            MaxPoolSize: 7,
            MinPoolSize: 3,
            ChangedSession: ChangedSessionBehavior.OriginalPool,
            WaitingForIdleSessionTimeout: TimeSpan.FromSeconds(9),
            ExpirationTimeout: TimeSpan.FromMinutes(2),
            PoolingEnabled: false,
            ConnectionTimeout: TimeSpan.FromSeconds(12));
        var partition = SnowflakeDbConnectionPool.Default.GetOrCreate(
            PoolKeyFactory.From(connectionString, password),
            config);

        Assert.Same(partition, SnowflakeDbConnectionPool.GetPoolPartition(connectionString, password));
        Assert.Equal(7, SnowflakeDbConnectionPool.GetMaxPoolSize(connectionString, password));
        Assert.Equal(3, SnowflakeDbConnectionPool.GetMinPoolSize(connectionString, password));
        Assert.Equal(0, SnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString, password));
        Assert.False(SnowflakeDbConnectionPool.GetPooling(connectionString, password));
        Assert.Equal(120, SnowflakeDbConnectionPool.GetExpirationTimeout(connectionString, password));
        Assert.Equal(12, SnowflakeDbConnectionPool.GetConnectionTimeout(connectionString, password));
        Assert.Equal(9, SnowflakeDbConnectionPool.GetWaitForIdleSessionTimeout(connectionString, password));
        Assert.Equal(ChangedSessionBehavior.OriginalPool, SnowflakeDbConnectionPool.GetChangedSession(connectionString, password));

        SnowflakeDbConnectionPool.ClearPool(connectionString, password);

        Assert.Same(partition, SnowflakeDbConnectionPool.GetPoolPartition(connectionString, password));
#pragma warning disable CS0618
        Assert.Same(partition, SnowflakeDbConnectionPool.GetPool(connectionString, password).Partition);
#pragma warning restore CS0618
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OauthClientSecretAndTokenSelectDifferentPartitions()
    {
        const string connectionString = "account=oauth-or-token";
        using var alpha = TestSecureString.From("alpha");
        using var alphaAgain = TestSecureString.From("alpha");
        using var beta = TestSecureString.From("beta");

        var absent = SnowflakeDbConnectionPool.GetPoolPartition(connectionString);
        var oauth = SnowflakeDbConnectionPool.GetPoolPartition(
            connectionString, password: null, oauthClientSecret: alpha);
        var oauthAgain = SnowflakeDbConnectionPool.GetPoolPartition(
            connectionString, password: null, oauthClientSecret: alphaAgain);
        var token = SnowflakeDbConnectionPool.GetPoolPartition(
            connectionString, password: null, token: alpha);
        var otherOauth = SnowflakeDbConnectionPool.GetPoolPartition(
            connectionString, password: null, oauthClientSecret: beta);

        Assert.Same(oauth, oauthAgain);
        Assert.NotSame(absent, oauth);
        Assert.NotSame(oauth, token);
        Assert.NotSame(oauth, otherOauth);
#pragma warning disable CS0618
        Assert.Same(oauth, SnowflakeDbConnectionPool.GetPool(connectionString, null, alpha).Partition);
        Assert.Same(token, SnowflakeDbConnectionPool.GetPool(connectionString, null, null, alpha).Partition);
#pragma warning restore CS0618
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GetPoolPartitionReadsMaxPoolSizeFromConnectionString()
    {
        const string connectionString = "account=parsed;maxPoolSize=7";

        var partition = SnowflakeDbConnectionPool.GetPoolPartition(connectionString);

        Assert.Equal(7, partition.MaxPoolSize);
#pragma warning disable CS0618
        Assert.Equal(7, SnowflakeDbConnectionPool.GetPool(connectionString).GetMaxPoolSize());
#pragma warning restore CS0618
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InvalidPoolSettingLeavesDefaultRegistryEmpty()
    {
        Skip.OnOldDriver("BD#pool-invalid-setting-exception-type", "pins the new driver's behavior");
        const string connectionString = "account=bad;maxPoolSize=nope";

        var fromPartition = Assert.Throws<SnowflakeConfigurationException>(() =>
            SnowflakeDbConnectionPool.GetPoolPartition(connectionString));
#pragma warning disable CS0618
        var fromPool = Assert.Throws<SnowflakeConfigurationException>(() => SnowflakeDbConnectionPool.GetPool(connectionString));
#pragma warning restore CS0618
        var fromStatic = Assert.Throws<SnowflakeConfigurationException>(() =>
            SnowflakeDbConnectionPool.GetMaxPoolSize(connectionString));

        Assert.All([fromPartition, fromPool, fromStatic], exception =>
            Assert.Equal(SFError.INVALID_CONNECTION_STRING.GetErrorCode(), exception.ErrorCode));
        Assert.Equal(0, SnowflakeDbConnectionPool.GetCurrentPoolSize());
        Assert.Equal(ConnectionPoolConfigParser.Default.MaxPoolSize, SnowflakeDbConnectionPool.GetMaxPoolSize());
        Assert.Equal(0, SnowflakeDbConnectionPool.Default.RegisteredKeyCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullConnectionStringThrowsArgumentNullException()
    {
        Skip.OnOldDriver("BD#pool-lookup-connection-string-not-validated", "pins the new driver's behavior");
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetPoolPartition(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetPoolPartition(null!, null, null, null));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetPooling(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetMinPoolSize(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetMaxPoolSize(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetCurrentPoolSize(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetExpirationTimeout(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetConnectionTimeout(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetWaitForIdleSessionTimeout(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.ClearPool(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetChangedSession(null!));
#pragma warning disable CS0618
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetPool(null!));
        AssertNullConnectionString(() => SnowflakeDbConnectionPool.GetPool(null!, null));
#pragma warning restore CS0618
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearAllPoolsDetachesPartitionsFromDefaultRegistry()
    {
        const string connectionString = "account=detach";
        var first = SnowflakeDbConnectionPool.GetPoolPartition(connectionString);

        SnowflakeDbConnectionPool.ClearAllPools();

        Assert.NotSame(first, SnowflakeDbConnectionPool.GetPoolPartition(connectionString));
        Assert.Equal(0, SnowflakeDbConnectionPool.GetCurrentPoolSize());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DifferingPartitionsThrowFromPublicAggregate()
    {
        SnowflakeDbConnectionPool.Default.GetOrCreate(
            PoolKeyFactory.From("account=max-a"),
            ConnectionPoolConfigParser.Default with { MaxPoolSize = 3 });
        SnowflakeDbConnectionPool.Default.GetOrCreate(
            PoolKeyFactory.From("account=max-b"),
            ConnectionPoolConfigParser.Default with { MaxPoolSize = 4 });

        var exception = Assert.Throws<SnowflakeDbException>(() => SnowflakeDbConnectionPool.GetMaxPoolSize());

        Assert.Equal(SFError.INCONSISTENT_RESULT_ERROR.GetErrorCode(), exception.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OpenOnTheDefaultRegistryIsCountedByThePublicStatics()
    {
        const string connectionString = "account=default-registry;minPoolSize=0";
        var transport = Substitute.For<ICoreTransport>();
        transport.HandleMessage(default!, default!, default!).ReturnsForAnyArgs(call => Success(call.ArgAt<string>(1)));
        var connection = new SnowflakeDbConnection(new DatabaseDriverServiceClient(transport), connectionString, SnowflakeDbConnectionPool.Default);

        connection.Open();

        Assert.Equal(1, SnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString));

        connection.Close();

        Assert.Equal(1, SnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString));

        SnowflakeDbConnectionPool.ClearPool(connectionString);

        Assert.Equal(0, SnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString));
    }

    private static TransportResponse Success(string method)
    {
        IMessage response = method switch
        {
            "database_new" => new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = 11, Magic = 1 } },
            "connection_new" => new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = 22, Magic = 2 } },
            _ => new ConnectionCloseResponse(),
        };
        var bytes = response.ToByteArray();
        return new TransportResponse(TransportResponse.CodeSuccess, new ArraySegment<byte>(bytes), null!);
    }

    private static void AssertNullConnectionString(Action call)
    {
        var exception = Assert.Throws<ArgumentNullException>(call);
        Assert.Equal("connectionString", exception.ParamName);
    }
}
