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
            "SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN",
            "SNOWFLAKE_RUNNING_INSIDE_SPCS",
            "SNOWFLAKE_TLS_CIPHERS",
            "SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES",
            "SF_TEMPORARY_CREDENTIAL_CACHE_DIR",
            "SNOWFLAKE_HOME",
            "SNOWFLAKE_DEFAULT_CONNECTION_NAME",
        ];

        string[] actual =
        [
            EnvVars.CrlValidityTime.Name,
            EnvVars.CrlCacheRemovalDelay.Name,
            EnvVars.SkipWarnForFilePermissionsVerification.Name,
            EnvVars.DisablePlatformDetection.Name,
            EnvVars.EnableAwsWifOutboundToken.Name,
            EnvVars.RunningInsideSpcs.Name,
            EnvVars.TlsCiphers.Name,
            EnvVars.WifAllowedHostSuffixes.Name,
            EnvVars.TemporaryCredentialDir.Name,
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
        Assert.Equal(EnvVarParseMode.Default, EnvVars.DisablePlatformDetection.ParseMode);
        Assert.Equal(EnvVarParseMode.Default, EnvVars.EnableAwsWifOutboundToken.ParseMode);
    }
}
