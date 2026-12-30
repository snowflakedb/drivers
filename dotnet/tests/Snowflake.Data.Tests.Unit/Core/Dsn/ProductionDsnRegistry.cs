using Snowflake.Data.Configuration;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

internal static class ProductionDsnRegistry
{
    internal static DsnParamsRegistry WithEnvironment(IEnvironmentFacade environment)
    {
        var removalDelay = new EnvironmentDaysInSeconds(EnvVars.CrlCacheRemovalDelay, 36_500, environment);
        return new(DsnParamsRegistry.Instance.Select(param => WithEnvironment(param, environment, removalDelay)));
    }

    internal static DsnParamsRegistry WithTelemetryFlushDefaults(IEnvironmentFacade environment, TelemetryFlushDefaults defaults) =>
        new(WithEnvironment(environment).Select(param =>
            ReferenceEquals(param, DsnParamsRegistry.TelemetryFlushSize)
                ? DsnParamsRegistry.TelemetryFlushSize with { ReadHandlers = [TelemetryDefaultValue.FlushSize(defaults)] }
                : ReferenceEquals(param, DsnParamsRegistry.TelemetryFlushIntervalMs)
                    ? DsnParamsRegistry.TelemetryFlushIntervalMs with { ReadHandlers = [TelemetryDefaultValue.FlushIntervalMs(defaults)] }
                    : param));

    private static DsnParam WithEnvironment(DsnParam param, IEnvironmentFacade environment, EnvironmentDaysInSeconds removalDelay) => param.Name switch
    {
        "CRL_VALIDITY_TIME" => DsnParamsRegistry.CrlValidityTime with
        {
            ReadHandlers = [new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, 36_500, environment)],
        },
        "CRL_ON_DISK_CACHE_REMOVAL_DELAY" => DsnParamsRegistry.CrlOnDiskCacheRemovalDelay with
        {
            ReadHandlers = [removalDelay],
        },
        "CRL_CACHE_START_CLEANUP" => DsnParamsRegistry.CrlCacheStartCleanup with
        {
            ReadHandlers = [new StartCrlCleanupWithEnvironmentRemovalDelay(removalDelay, DsnParamsRegistry.CrlOnDiskCacheRemovalDelay.Name)],
        },
        "CHUNK_DOWNLOAD_READ_TIMEOUT" => DsnParamsRegistry.ChunkDownloadReadTimeout with
        {
            ReadHandlers = [new EnvironmentSeconds(EnvVars.ChunkDownloadIdleTimeout, environment)],
        },
        _ => param,
    };
}
