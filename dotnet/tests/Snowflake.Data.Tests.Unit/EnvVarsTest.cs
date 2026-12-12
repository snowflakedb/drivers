using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Configuration;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit;

[Trait("Category", "Unit")]
public class EnvVarsTest
{
    [SnowflakeFact]
    public void ShouldNameEntriesAfterTheVariablesTheDriverReads()
    {
        string[] expected =
        [
            "SF_CRL_VALIDITY_TIME",
            "SF_CRL_CACHE_REMOVAL_DELAY",
            "SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE",
            "SNOWFLAKE_DISABLE_PLATFORM_DETECTION",
            "SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS",
            "SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE",
            "SNOWFLAKE_RUNNING_INSIDE_XP",
            "SNOWFLAKE_TROUBLESHOOTING_ENABLED",
            "SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH",
            "SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN",
            "SNOWFLAKE_RUNNING_INSIDE_SPCS",
            "SNOWFLAKE_TLS_CIPHERS",
            "SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES",
            "SF_TEMPORARY_CREDENTIAL_CACHE_DIR",
            "SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME",
            "MANAGED_IDENTITY_CLIENT_ID",
            "DEFAULT_IDENTITY_CLIENT_ID",
            "IDENTITY_ENDPOINT",
            "IDENTITY_HEADER",
            "MSI_ENDPOINT",
            "MSI_SECRET",
            "AZURE_CLIENT_ID",
            "AZURE_TENANT_ID",
            "AZURE_FEDERATED_TOKEN_FILE",
            "AWS_EC2_METADATA_SERVICE_ENDPOINT",
            "SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT",
            "SNOWFLAKE_HOME",
            "SNOWFLAKE_DEFAULT_CONNECTION_NAME",
        ];

        string[] actual =
        [
            EnvVars.CrlValidityTime.Name,
            EnvVars.CrlCacheRemovalDelay.Name,
            EnvVars.SkipWarnForFilePermissionsVerification.Name,
            EnvVars.DisablePlatformDetection.Name,
            EnvVars.PlatformDetectionTimeoutMs.Name,
            EnvVars.DisableHttpClientCache.Name,
            EnvVars.RunningInsideXp.Name,
            EnvVars.TroubleshootingEnabled.Name,
            EnvVars.TroubleshootingReportPath.Name,
            EnvVars.EnableAwsWifOutboundToken.Name,
            EnvVars.RunningInsideSpcs.Name,
            EnvVars.TlsCiphers.Name,
            EnvVars.WifAllowedHostSuffixes.Name,
            EnvVars.TemporaryCredentialDir.Name,
            EnvVars.CredentialCacheFileName.Name,
            EnvVars.ManagedIdentityClientId.Name,
            EnvVars.DefaultIdentityClientId.Name,
            EnvVars.IdentityEndpoint.Name,
            EnvVars.IdentityHeader.Name,
            EnvVars.MsiEndpoint.Name,
            EnvVars.MsiSecret.Name,
            EnvVars.AzureClientId.Name,
            EnvVars.AzureTenantId.Name,
            EnvVars.AzureFederatedTokenFile.Name,
            EnvVars.AwsEc2MetadataServiceEndpoint.Name,
            EnvVars.ChunkDownloadIdleTimeout.Name,
            EnvVars.SnowflakeHome.Name,
            EnvVars.DefaultConnectionName.Name,
        ];

        Assert.Equal(expected, actual);
    }

    [SnowflakeFact]
    public void ShouldDefaultCrlSettingsToUnsetAndConnectionNameToDefault()
    {
        Assert.Null(EnvVars.CrlValidityTime.DefaultValue);
        Assert.Null(EnvVars.CrlCacheRemovalDelay.DefaultValue);
        Assert.Equal("default", EnvVars.DefaultConnectionName.DefaultValue);
    }

    [SnowflakeFact]
    public void ShouldReadVariablesThatSfCoreChecksOnlyForPresenceAsPresence()
    {
        Assert.Equal(EnvVarParseMode.Presence, EnvVars.SkipWarnForFilePermissionsVerification.ParseMode);
        Assert.Equal(EnvVarParseMode.Presence, EnvVars.RunningInsideSpcs.ParseMode);
        Assert.Equal(EnvVarParseMode.Presence, EnvVars.RunningInsideXp.ParseMode);
        Assert.Equal(EnvVarParseMode.Default, EnvVars.DisablePlatformDetection.ParseMode);
        Assert.Equal(EnvVarParseMode.Default, EnvVars.EnableAwsWifOutboundToken.ParseMode);
    }

    [SnowflakeTheory]
    [InlineData("", true)]
    [InlineData("false", true)]
    [InlineData(null, false)]
    public void ShouldReadRunningInsideXpAsSetWheneverItIsPresent(string? value, bool expected)
    {
        Assert.Equal(expected, FacadeReturning(value).GetBool(EnvVars.RunningInsideXp));
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("TRUE", true)]
    [InlineData("1", true)]
    [InlineData(" true ", false)]
    [InlineData(" 1 ", false)]
    [InlineData("yes", false)]
    [InlineData("on", false)]
    public void ShouldReadDisableHttpClientCacheAsSfCoreEnvFlagDoes(string value, bool expected)
    {
        Assert.Equal(expected, FacadeReturning(value).GetBool(EnvVars.DisableHttpClientCache));
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("1", true)]
    [InlineData("yes", true)]
    [InlineData("On", true)]
    [InlineData("no", false)]
    [InlineData(" true ", false)]
    [InlineData("enabled", false)]
    public void ShouldReadTroubleshootingEnabledAsSfCoreBoolTokenDoes(string value, bool expected)
    {
        Assert.Equal(expected, FacadeReturning(value).GetBool(EnvVars.TroubleshootingEnabled));
    }

    [SnowflakeTheory]
    [InlineData("3000000000", 3000000000L)]
    [InlineData(" -5 ", -5L)]
    public void ShouldReadPlatformDetectionTimeoutAsSixtyFourBitInteger(string value, long expected)
    {
        Assert.Equal(expected, FacadeReturning(value).GetNullableLong(EnvVars.PlatformDetectionTimeoutMs));
    }

    private static EnvironmentFacade FacadeReturning(string? value) =>
        new(NullLogger.Instance, _ => value, () => ["app"]);
}
