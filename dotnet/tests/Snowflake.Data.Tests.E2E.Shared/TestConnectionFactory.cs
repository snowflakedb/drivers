using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Config;
using Snowflake.Data.Tests.E2E.Config;
using Snowflake.Data.Tests.E2E.Legacy;
using Snowflake.Data.Tests.Utilities;
using NewSnowflakeDbConnection = Snowflake.Data.Client.SnowflakeDbConnection;

namespace Snowflake.Data.Tests.E2E;

public sealed class TestConnectionFactory : ITestConnectionFactory
{
    private const string ResultFormatKey = "DOTNET_QUERY_RESULT_FORMAT";

    public TestDriver.Kind Driver { get; } =
        GlobalState.UseOldDriver ? TestDriver.Kind.Old : TestDriver.Kind.New;

    public ISnowflakeDbConnection Create(ITestOutputHelper? testOutputHelper, string? connectionStringOverride = null)
    {
        var connStr = connectionStringOverride ?? BuildConnectionString(testOutputHelper);

        if (Driver == TestDriver.Kind.Old)
            return new LegacySnowflakeConnection(connStr);

        // An empty connection string reads the connection from connections.toml; any key would stop that.
        // The pool keys partitions by the exact connection string, so a string that already selects the result format
        // is passed unchanged. So is a malformed one, which an appended pair can turn into a string that parses.
        if (connStr.Length == 0 || !NeedsResultFormat(connStr))
            return new NewSnowflakeDbConnection(connStr);

        connStr = connStr.TrimEnd(';') + $";{ResultFormatKey}={TestResultFormat.Current}";
        return new NewSnowflakeDbConnection(connStr);
    }

    private static bool NeedsResultFormat(string connectionString)
    {
        var builder = new DbConnectionStringBuilder();
        try
        {
            builder.ConnectionString = connectionString;
        }
        catch (ArgumentException)
        {
            return false;
        }

        return !builder.ContainsKey(ResultFormatKey);
    }

    private static string BuildConnectionString(ITestOutputHelper? testOutputHelper)
    {
        ParametersReader.Init(testOutputHelper);
        RsaKeyUtils.Init(testOutputHelper);

        var builder = new ConnectionStringBuilder();
        builder
            .WithAccount(ParametersReader.Get("SNOWFLAKE_TEST_ACCOUNT"))
            .WithUser(ParametersReader.Get("SNOWFLAKE_TEST_USER"))
            .WithWarehouse(ParametersReader.Get("SNOWFLAKE_TEST_WAREHOUSE"))
            .WithDatabase(ParametersReader.Get("SNOWFLAKE_TEST_DATABASE"))
            .WithSchema(ParametersReader.Get("SNOWFLAKE_TEST_SCHEMA"))
            .WithRole(ParametersReader.Get("SNOWFLAKE_TEST_ROLE"));

        var pat = ParametersReader.Get("SNOWFLAKE_TEST_PAT");
        if (!string.IsNullOrEmpty(pat))
        {
            var authBuilder = builder.WithPat(pat);
            return AppendOldDriverDefaults(authBuilder.Build());
        }

        if (string.IsNullOrEmpty(pat) && RsaKeyUtils.TryDiscoverRsaKeyFile(out var path))
        {
            var authBuilder = builder.WithKeyFile(path);
            return AppendOldDriverDefaults(authBuilder.Build());
        }

        return AppendOldDriverDefaults(builder.Build());
    }

    private static string AppendOldDriverDefaults(string connectionString)
    {
        if (!GlobalState.UseOldDriver)
            return connectionString;

        return connectionString.TrimEnd(';')
            + ";poolingEnabled=false;waitingForIdleSessionTimeout=1s";
    }
}
