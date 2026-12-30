namespace Snowflake.Data.Tests.Unit.Telemetry;

/// <summary>
/// Tests that set <see cref="Snowflake.Data.Telemetry.TelemetryFlushDefaults.Shared"/>. They run on their own, after
/// the parallel tests, so a connection string that another test resolves with the production registry never picks up
/// the defaults they set.
/// </summary>
[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class TelemetryFlushDefaultsCollection
{
    public const string Name = "TelemetryFlushDefaults";
}
