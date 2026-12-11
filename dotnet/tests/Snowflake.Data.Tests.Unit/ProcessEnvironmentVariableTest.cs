using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Unit;

[Collection(ProcessEnvironmentCollection.Name)]
[Trait("Category", "Unit")]
public class ProcessEnvironmentVariableTest : IDisposable
{
    private const string Name = "SNOWFLAKE_UD_TEST_PROCESS_ENVIRONMENT_VARIABLE";

    [SnowflakeFact]
    public void SetPublishesValueToManagedAndNativeEnvironment()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        using var variable = ProcessEnvironmentVariable.Set(Name, "value");

        Assert.Equal("value", Environment.GetEnvironmentVariable(Name));
        Assert.Equal("value", NativeEnvironment.Get(Name));
    }

    [SnowflakeFact]
    public void SetWithNullRemovesVariableFromManagedAndNativeEnvironment()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        NativeEnvironment.Set(Name, "present");
        Environment.SetEnvironmentVariable(Name, "present");
        using var variable = ProcessEnvironmentVariable.Set(Name, null);

        Assert.Null(Environment.GetEnvironmentVariable(Name));
        Assert.Null(NativeEnvironment.Get(Name));
    }

    [SnowflakeFact]
    public void DisposeRestoresPreviousValueInManagedAndNativeEnvironment()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        using var original = ProcessEnvironmentVariable.Set(Name, "original");
        using (ProcessEnvironmentVariable.Set(Name, "overridden"))
        {
            Assert.Equal("overridden", NativeEnvironment.Get(Name));
        }

        Assert.Equal("original", Environment.GetEnvironmentVariable(Name));
        Assert.Equal("original", NativeEnvironment.Get(Name));
    }

    [SnowflakeFact]
    public void DisposeRestoresAbsenceWhenVariableWasUnset()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        NativeEnvironment.Set(Name, null);
        Environment.SetEnvironmentVariable(Name, null);

        using (ProcessEnvironmentVariable.Set(Name, "temporary"))
        {
        }

        Assert.Null(Environment.GetEnvironmentVariable(Name));
        Assert.Null(NativeEnvironment.Get(Name));
    }

    [SnowflakeFact]
    public void DisposeRestoresTheValueBeforeEachNestedSet()
    {
        Skip.When(!NativeEnvironment.IsSupported, "the native environment is read through libc");
        using var outer = ProcessEnvironmentVariable.Set(Name, "first");
        using (ProcessEnvironmentVariable.Set(Name, "second"))
        {
            Assert.Equal("second", NativeEnvironment.Get(Name));
            using (ProcessEnvironmentVariable.Set(Name, null))
            {
                Assert.Null(NativeEnvironment.Get(Name));
            }

            Assert.Equal("second", NativeEnvironment.Get(Name));
        }

        Assert.Equal("first", NativeEnvironment.Get(Name));
    }

    public void Dispose()
    {
        Environment.SetEnvironmentVariable(Name, null);
        NativeEnvironment.Set(Name, null);
    }
}
