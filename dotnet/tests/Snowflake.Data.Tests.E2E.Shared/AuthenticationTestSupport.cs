using System.Globalization;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

public static class AuthenticationTestSupport
{
    private const string ValidationHost = "auth-validation.snowflakecomputing.com";

    public static string ValidationConnectionString(params string[] settings) =>
        string.Join(";", new[] { "account=authtest", $"host={ValidationHost}" }.Concat(settings));

    public static string LiveConnectionString(ITestOutputHelper output, params string[] settings)
    {
        ParametersReader.Init(output);
        var session = new (string Key, string Parameter)[]
        {
            ("account", "SNOWFLAKE_TEST_ACCOUNT"),
            ("host", "SNOWFLAKE_TEST_HOST"),
            ("warehouse", "SNOWFLAKE_TEST_WAREHOUSE"),
            ("db", "SNOWFLAKE_TEST_DATABASE"),
            ("schema", "SNOWFLAKE_TEST_SCHEMA"),
            ("role", "SNOWFLAKE_TEST_ROLE"),
        };
        var parts = session
            .Select(entry => (entry.Key, Value: ParametersReader.Get(entry.Parameter)))
            .Where(entry => !string.IsNullOrEmpty(entry.Value))
            .Select(entry => $"{entry.Key}={(entry.Key == "host" ? TlsHostName(entry.Value!) : entry.Value)}");
        return string.Join(";", parts.Concat(settings));
    }

    public static ISnowflakeDbConnection CreateConnection(ITestOutputHelper output, string connectionString) =>
        new TestConnectionFactory().Create(output, connectionString);

    public static void AssertSimpleQuerySucceeds(ISnowflakeDbConnection connection)
    {
        Assert.Equal(ConnectionState.Open, connection.State);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT 1";
        Assert.Equal(1, Convert.ToInt32(command.ExecuteScalar(), CultureInfo.InvariantCulture));
    }

    public static void AssertMessageContains(Exception exception, string expected) =>
        Assert.Contains(expected, exception.Message, StringComparison.OrdinalIgnoreCase);

    // Snowflake certificates name the account host with hyphens; the old driver connects to an
    // explicit host as given, so an account-style host with underscores fails TLS there.
    private static string TlsHostName(string host) =>
        TestDriver.Current == TestDriver.Kind.Old ? host.Replace('_', '-') : host;
}
