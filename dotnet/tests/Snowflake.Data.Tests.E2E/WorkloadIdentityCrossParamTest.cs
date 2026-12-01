using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class WorkloadIdentityCrossParamTest : LiveE2ETestBase
{
    public WorkloadIdentityCrossParamTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    public void ShouldRejectWorkloadIdentityParameterUnderAnotherAuthenticator()
    {
        using var probe = Fixture.Factory.Create(Output);
        using var connection = Fixture.Factory.Create(Output, $"{probe.ConnectionString};workload_identity_provider=AWS");

        if (BehaviorDifference.NewDriverOnly("BD#wif-params-require-workload-identity-authenticator"))
        {
            var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);

            Assert.Contains("workload_identity_provider", exception.Message, StringComparison.OrdinalIgnoreCase);
            Assert.Contains("WORKLOAD_IDENTITY", exception.Message, StringComparison.Ordinal);
            return;
        }

        connection.Open();

        Assert.Equal(ConnectionState.Open, connection.State);
    }
}
