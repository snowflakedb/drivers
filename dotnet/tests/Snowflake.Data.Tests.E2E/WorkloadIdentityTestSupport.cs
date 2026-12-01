using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

internal static class WorkloadIdentityTestSupport
{
    internal const string ValidationHost = "wif-validation.snowflakecomputing.com";

    internal static string ValidationConnectionString(params string[] settings) =>
        string.Join(";", new[] { "account=wiftest", $"host={ValidationHost}", "authenticator=WORKLOAD_IDENTITY" }.Concat(settings));

    internal static ISnowflakeDbConnection CreateConnection(ITestOutputHelper output, string connectionString) =>
        new TestConnectionFactory().Create(output, connectionString);

    internal static void AssertMessageContains(Exception exception, string expected) =>
        Assert.Contains(expected, exception.Message, StringComparison.OrdinalIgnoreCase);
}
