using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class WorkloadIdentityCrossParamTest : LiveE2ETestBase
{
    public WorkloadIdentityCrossParamTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    public void ShouldIgnoreWorkloadIdentityParameterUnderAnotherAuthenticator()
    {
        using var probe = Fixture.Factory.Create(Output);
        using var connection = Fixture.Factory.Create(Output, $"{probe.ConnectionString};workload_identity_provider=AWS");

        connection.Open();

        Assert.Equal(ConnectionState.Open, connection.State);
    }
}
