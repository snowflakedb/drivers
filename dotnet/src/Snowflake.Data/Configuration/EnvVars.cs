namespace Snowflake.Data.Configuration;

internal static class EnvVars
{
    internal static readonly EnvVar<int?> CrlValidityTime = new("SF_CRL_VALIDITY_TIME", null);

    internal static readonly EnvVar<int?> CrlCacheRemovalDelay = new("SF_CRL_CACHE_REMOVAL_DELAY", null);
}
