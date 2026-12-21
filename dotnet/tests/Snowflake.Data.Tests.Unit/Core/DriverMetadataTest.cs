using Snowflake.Data.Core;

namespace Snowflake.Data.Tests.Unit.Core;

[Trait("Category", "Unit")]
public sealed class DriverMetadataTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverVersionHasNoBuildMetadata()
    {
        // sf_core reads a release type from everything after the numeric part, so "+<commit>" would end up in it.
        Assert.DoesNotContain("+", DriverMetadata.DriverVersion);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverVersionIsTheProjectVersion()
    {
        Assert.Equal(ProjectVersion.Value, DriverMetadata.DriverVersion);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverVersionKeepsTheProjectPrereleaseSuffix()
    {
        Assert.Equal(ProjectVersion.PrereleaseSuffix(ProjectVersion.Value), ProjectVersion.PrereleaseSuffix(DriverMetadata.DriverVersion));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverVersionMatchesAssemblyVersion()
    {
        var assemblyVersion = typeof(DriverMetadata).Assembly.GetName().Version!;

        Assert.Equal(0, assemblyVersion.Revision);
        Assert.Equal($"{assemblyVersion.Major}.{assemblyVersion.Minor}.{assemblyVersion.Build}", DriverMetadata.DriverVersion.Split('-')[0]);
    }
}
