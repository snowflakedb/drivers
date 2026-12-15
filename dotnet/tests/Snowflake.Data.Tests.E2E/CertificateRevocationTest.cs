using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class CertificateRevocationTest : LiveE2ETestBase
{
    public CertificateRevocationTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    public async Task ShouldOpenConnectionWithCertRevocationCheckEnabledAsync()
    {
        Skip.When(true, "Temporarily ignored");
        Skip.For(SkipCondition.SkipOnCI, "Test is skipped on CI.");

        const string crlSetting = "CERTREVOCATIONCHECKMODE=ENABLED";
        using var probe = Fixture.Factory.Create(Output);
        var connectionString = $"{probe.ConnectionString};{crlSetting}";
        using var connection = Fixture.Factory.Create(Output, connectionString);

        await connection.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Open, connection.State);
    }
}
