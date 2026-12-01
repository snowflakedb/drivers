using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Unit;

[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class ProcessEnvironmentCollection
{
    public const string Name = "ProcessEnvironment";
}

[Collection(ProcessEnvironmentCollection.Name)]
[Trait("Category", "Unit")]
public class ProcessEnvironmentTest : IDisposable
{
    private const string Name = "SNOWFLAKE_UD_TEST_PROCESS_ENVIRONMENT";

    [SnowflakeFact]
    public void ShouldExposeOverriddenVariableToNativeCodeAndRestoreIt()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        ProcessEnvironment.Set(Name, "original");

        using (ProcessEnvironment.Override(Name, "overridden"))
        {
            Assert.Equal("overridden", NativeEnvironment.Get(Name));
        }

        Assert.Equal("original", NativeEnvironment.Get(Name));
    }

    public void Dispose() => ProcessEnvironment.Set(Name, null);
}
