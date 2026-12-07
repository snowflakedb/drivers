using System.Globalization;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class CrlEnabledTest : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    public CrlEnabledTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: Should connect and select with CRL enabled
    [SnowflakeFact]
    public async Task ShouldConnectAndSelectWithCrlEnabledAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        var crlSetting = BehaviorDifference.OldDriverOnly("BD#cert-revocation-check-mode-key-not-recognized")
            ? "CERTREVOCATIONCHECKMODE=ENABLED"
            : "crl_check_mode=ENABLED";
        connection.ConnectionString += $";{crlSetting}";
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT 1" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1";
        var result = await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false);

        // Then the request attempt should be successful
        Assert.Equal(1L, Convert.ToInt64(result, CultureInfo.InvariantCulture));
    }
}
