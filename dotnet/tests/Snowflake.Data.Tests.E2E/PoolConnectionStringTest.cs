namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "Unit")]
public sealed class PoolConnectionStringTest
{
    private const string BaseConnectionString = "account=test_account;user=test_user";
    private const string PoolSettings = "application=Shared;minPoolSize=0;poolingEnabled=true";

    private readonly TestConnectionFactory _factory = new();

    [SnowflakeFact]
    public void ShouldOpenWrappedFactoryConnectionStringUnchanged()
    {
        var connectionString = PoolConnectionString.Wrap(ConnectionStringOf(BaseConnectionString), PoolSettings);

        Assert.Equal(connectionString, ConnectionStringOf(connectionString));
    }

    [SnowflakeFact]
    public void ShouldOpenMalformedConnectionStringUnchanged()
    {
        const string malformed = "bad connection string";

        Assert.Equal(malformed, ConnectionStringOf(malformed));
    }

    [SnowflakeFact]
    public void ShouldWrapEveryCallIntoItsOwnPoolConnectionString()
    {
        Assert.NotEqual(
            PoolConnectionString.Wrap(BaseConnectionString, PoolSettings),
            PoolConnectionString.Wrap(BaseConnectionString, PoolSettings));
    }

    [SnowflakeFact]
    public void ShouldKeepTheTrailingSeparatorOfTheSettingsWhenWrapping()
    {
        Assert.EndsWith(";", PoolConnectionString.Wrap(BaseConnectionString, PoolSettings + ";"));
    }

    private string ConnectionStringOf(string connectionString)
    {
        using var connection = _factory.Create(null, connectionString);
        return connection.ConnectionString;
    }
}
