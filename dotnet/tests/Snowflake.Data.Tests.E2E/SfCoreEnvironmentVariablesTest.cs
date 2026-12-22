using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Configuration;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Checks that sf_core reads the process environment variables the dotnet driver relies on. These tests exercise the
/// new driver only, because the old driver does not pass the variables to sf_core.
/// </summary>
[Collection(ProcessEnvironmentCollection.Name)]
[Trait("Category", "Dsn")]
public sealed class SfCoreEnvironmentVariablesTest : LiveE2ETestBase
{
    private const string UnlistedWifHost = "wif-allowlist.drivers.invalid";
    private const string WifRefusalMessage = "Refusing to send a Workload Identity attestation to";

    public SfCoreEnvironmentVariablesTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    public async Task ShouldOpenWithCipherListNamingSuitesOfBothTlsVersionsAsync()
    {
        SkipOnOldDriver();
        using var ciphers = ProcessEnvironmentVariable.Set(EnvVars.TlsCiphers.Name, "TLS_AES_256_GCM_SHA384:ECDHE-RSA-AES128-GCM-SHA256");
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldIgnoreBlankCipherListAsync()
    {
        SkipOnOldDriver();
        using var ciphers = ProcessEnvironmentVariable.Set(EnvVars.TlsCiphers.Name, "   ");
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldFailToOpenWhenCipherListNamesNoSuiteAsync()
    {
        SkipOnOldDriver();
        using var ciphers = ProcessEnvironmentVariable.Set(EnvVars.TlsCiphers.Name, ":");
        using var conn = CreateUnpooledConnection();

        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        Assert.IsAssignableFrom<Snowflake.Data.Client.SnowflakeDbException>(thrown);
        Assert.Contains($"{EnvVars.TlsCiphers.Name} contains no cipher names", thrown.Message);
    }

    [SnowflakeFact]
    public async Task ShouldFailToOpenWhenCipherListNamesUnknownSuiteAsync()
    {
        SkipOnOldDriver();
        using var ciphers = ProcessEnvironmentVariable.Set(EnvVars.TlsCiphers.Name, "NOT_A_CIPHER_SUITE");
        using var conn = CreateUnpooledConnection();

        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        Assert.IsAssignableFrom<Snowflake.Data.Client.SnowflakeDbException>(thrown);
        Assert.Contains($"{EnvVars.TlsCiphers.Name} does not recognize 'NOT_A_CIPHER_SUITE'", thrown.Message);
    }

    [SnowflakeFact]
    public async Task ShouldRefuseWorkloadIdentityAttestationToHostOutsideDefaultAllowlistAsync()
    {
        SkipOnOldDriver();
        using var suffixes = ProcessEnvironmentVariable.Set(EnvVars.WifAllowedHostSuffixes.Name, null);
        using var conn = CreateUnpooledConnection(WorkloadIdentityConnectionString(UnlistedWifHost));

        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        Assert.Contains($"{WifRefusalMessage} '{UnlistedWifHost}'", thrown.Message);
    }

    [SnowflakeTheory]
    [InlineData("drivers.invalid")]
    [InlineData("DRIVERS.INVALID")]
    [InlineData("other.invalid,drivers.invalid")]
    [InlineData(" , ,drivers.invalid")]
    public async Task ShouldNotRefuseWorkloadIdentityHostMatchingExtraSuffixAsync(string suffixes)
    {
        SkipOnOldDriver();
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.WifAllowedHostSuffixes.Name, suffixes);
        using var conn = CreateUnpooledConnection(WorkloadIdentityConnectionString(UnlistedWifHost));

        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        Assert.DoesNotContain(WifRefusalMessage, thrown.Message);
    }

    [SnowflakeTheory]
    [InlineData("other.invalid", UnlistedWifHost)]
    [InlineData("drivers.invalid", "xdrivers.invalid")]
    public async Task ShouldRefuseWorkloadIdentityHostOutsideExtraSuffixesAsync(string suffixes, string host)
    {
        SkipOnOldDriver();
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.WifAllowedHostSuffixes.Name, suffixes);
        using var conn = CreateUnpooledConnection(WorkloadIdentityConnectionString(host));

        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        Assert.Contains($"{WifRefusalMessage} '{host}'", thrown.Message);
    }

    [SnowflakeTheory]
    [InlineData("true")]
    [InlineData("TRUE")]
    [InlineData("false")]
    [InlineData("not-a-boolean")]
    public async Task ShouldOpenWhateverTheDisablePlatformDetectionValueAsync(string value)
    {
        SkipOnOldDriver();
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.DisablePlatformDetection.Name, value);
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeTheory]
    [InlineData("100")]
    [InlineData("0")]
    [InlineData("-5")]
    [InlineData("999999")]
    [InlineData("  ")]
    [InlineData("not-a-number")]
    public async Task ShouldOpenWhateverThePlatformDetectionTimeoutValueAsync(string value)
    {
        SkipOnOldDriver();
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.PlatformDetectionTimeoutMs.Name, value);
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeTheory]
    [InlineData("5")]
    [InlineData("0")]
    public async Task ShouldOpenWithChunkDownloadIdleTimeoutAsync(string seconds)
    {
        SkipOnOldDriver();
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.ChunkDownloadIdleTimeout.Name, seconds);
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldOpenWithSpcsMarkerWhenTokenFileIsMissingAsync()
    {
        SkipOnOldDriver();
        Skip.When(File.Exists("/snowflake/session/spcs_token"), "the SPCS token file exists on this machine");
        using var variable = ProcessEnvironmentVariable.Set(EnvVars.RunningInsideSpcs.Name, string.Empty);
        using var conn = CreateUnpooledConnection();

        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldOpenWithExistingCredentialCacheDirAsync()
    {
        SkipOnOldDriver();
        var directory = Path.Combine(Path.GetTempPath(), $"credential_cache_{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        try
        {
            using var variable = ProcessEnvironmentVariable.Set(EnvVars.TemporaryCredentialDir.Name, directory);
            using var conn = CreateUnpooledConnection();

            await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.Equal(1, await SelectOneAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false));
        }
        finally
        {
            Directory.Delete(directory, true);
        }
    }

    private static void SkipOnOldDriver() =>
        Skip.When(TestDriver.Current == TestDriver.Kind.Old, "sf_core reads these variables only in the new driver");

    /// <summary>
    /// Creates a connection that does not pool its session. sf_core reads the variables when it logs in, and an idle
    /// pooled session opened earlier would let <c>Open</c> skip the login.
    /// </summary>
    private ISnowflakeDbConnection CreateUnpooledConnection(string? connectionString = null)
    {
        if (connectionString is null)
        {
            using var probe = Fixture.Factory.Create(Output);
            connectionString = probe.ConnectionString;
        }

        return Fixture.Factory.Create(Output, connectionString.TrimEnd(';') + ";poolingEnabled=false");
    }

    private static async Task<int> SelectOneAsync(ISnowflakeDbConnection conn, CancellationToken cancellationToken)
    {
        using var command = conn.CreateCommand();
        command.CommandText = "SELECT 1";
        return Convert.ToInt32(await command.ExecuteScalarAsync(cancellationToken).ConfigureAwait(false), CultureInfo.InvariantCulture);
    }

    /// <summary>
    /// Builds a WORKLOAD_IDENTITY connection to <paramref name="host"/> on the account of the base test connection.
    /// The base connection's credentials are dropped so that the only authenticator is workload identity.
    /// </summary>
    private string WorkloadIdentityConnectionString(string host)
    {
        using var baseConnection = Fixture.Factory.Create(Output);
        var baseSettings = new DbConnectionStringBuilder { ConnectionString = baseConnection.ConnectionString };
        var settings = new DbConnectionStringBuilder
        {
            ["account"] = baseSettings["account"],
            ["host"] = host,
            ["authenticator"] = "WORKLOAD_IDENTITY",
            ["workload_identity_provider"] = "AWS",
            ["login_timeout"] = "15",
        };
        return settings.ConnectionString;
    }
}
