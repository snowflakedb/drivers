namespace Snowflake.Data.Configuration;

/// <summary>
/// Product environment variables that the driver or sf_core reads. Each entry has the type and parse mode that make
/// an <see cref="EnvironmentFacade"/> read agree with sf_core. Only the CRL entries are read by managed code; sf_core
/// reads the others from the process environment.
/// </summary>
// TODO(SNOW-4534239): more environment variables are added here.
internal static class EnvVars
{
    internal static readonly EnvVar<int?> CrlValidityTime = new("SF_CRL_VALIDITY_TIME", null);

    internal static readonly EnvVar<int?> CrlCacheRemovalDelay = new("SF_CRL_CACHE_REMOVAL_DELAY", null);

    internal static readonly EnvVar<bool> SkipWarnForFilePermissionsVerification = new("SF_SKIP_WARNING_FOR_READ_PERMISSIONS_ON_CONFIG_FILE", false, EnvVarParseMode.Presence);

    internal static readonly EnvVar<bool> DisablePlatformDetection = new("SNOWFLAKE_DISABLE_PLATFORM_DETECTION", false);

    internal static readonly EnvVar<long?> PlatformDetectionTimeoutMs = new("SNOWFLAKE_PLATFORM_DETECTION_TIMEOUT_MS", null);

    internal static readonly EnvVar<bool> DisableHttpClientCache = new("SNOWFLAKE_DISABLE_HTTP_CLIENT_CACHE", false, EnvVarParseMode.TrueOrOne);

    internal static readonly EnvVar<bool> RunningInsideXp = new("SNOWFLAKE_RUNNING_INSIDE_XP", false, EnvVarParseMode.Presence);

    internal static readonly EnvVar<bool> TroubleshootingEnabled = new("SNOWFLAKE_TROUBLESHOOTING_ENABLED", false, EnvVarParseMode.BoolToken);

    internal static readonly EnvVar<string?> TroubleshootingReportPath = new("SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH", null);

    internal static readonly EnvVar<bool> EnableAwsWifOutboundToken = new("SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN", false);

    internal static readonly EnvVar<bool> RunningInsideSpcs = new("SNOWFLAKE_RUNNING_INSIDE_SPCS", false, EnvVarParseMode.Presence);

    internal static readonly EnvVar<string?> TlsCiphers = new("SNOWFLAKE_TLS_CIPHERS", null);

    internal static readonly EnvVar<string?> WifAllowedHostSuffixes = new("SNOWFLAKE_WIF_ALLOWED_HOST_SUFFIXES", null);

    internal static readonly EnvVar<string?> TemporaryCredentialDir = new("SF_TEMPORARY_CREDENTIAL_CACHE_DIR", null);

    internal static readonly EnvVar<string?> SnowflakeHome = new("SNOWFLAKE_HOME", null);

    internal static readonly EnvVar<string?> CredentialCacheFileName = new("SF_TEMPORARY_CREDENTIAL_CACHE_FILE_NAME", null);

    internal static readonly EnvVar<string?> ManagedIdentityClientId = new("MANAGED_IDENTITY_CLIENT_ID", null);

    internal static readonly EnvVar<string?> DefaultIdentityClientId = new("DEFAULT_IDENTITY_CLIENT_ID", null);

    internal static readonly EnvVar<string?> IdentityEndpoint = new("IDENTITY_ENDPOINT", null);

    internal static readonly EnvVar<string?> IdentityHeader = new("IDENTITY_HEADER", null);

    internal static readonly EnvVar<string?> MsiEndpoint = new("MSI_ENDPOINT", null);

    internal static readonly EnvVar<string?> MsiSecret = new("MSI_SECRET", null);

    internal static readonly EnvVar<string?> AzureClientId = new("AZURE_CLIENT_ID", null);

    internal static readonly EnvVar<string?> AzureTenantId = new("AZURE_TENANT_ID", null);

    internal static readonly EnvVar<string?> AzureFederatedTokenFile = new("AZURE_FEDERATED_TOKEN_FILE", null);

    internal static readonly EnvVar<string?> AwsEc2MetadataServiceEndpoint = new("AWS_EC2_METADATA_SERVICE_ENDPOINT", null);

    internal static readonly EnvVar<int?> ChunkDownloadIdleTimeout = new("SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT", null);

    internal static readonly EnvVar<string?> DefaultConnectionName = new("SNOWFLAKE_DEFAULT_CONNECTION_NAME", "default");
}
