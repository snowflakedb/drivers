#if NETFRAMEWORK
using Snowflake.Data.Interop;

namespace Snowflake.Data.Tests.Interop;

[Trait("Category", "Interop")]
public sealed class SfCoreLibraryLoaderFrameworkTest
{
    private const string AssemblyDirectory = @"C:\app\bin";

    [SnowflakeTheory]
    [InlineData(Architecture.X86, @"C:\app\bin\runtimes\win-x86\native\sf_core.dll")]
    [InlineData(Architecture.X64, @"C:\app\bin\runtimes\win-x64\native\sf_core.dll")]
    [InlineData(Architecture.Arm64, @"C:\app\bin\runtimes\win-arm64\native\sf_core.dll")]
    public void TheLibraryPathIsTheRuntimesDirectoryOfTheProcessArchitecture(Architecture architecture, string expected)
    {
        Assert.Equal(expected, SfCoreLibraryLoader.LibraryPath(AssemblyDirectory, architecture));
    }

    [SnowflakeFact]
    public void AnArchitectureWithoutAnSfCoreBuildHasNoLibraryPath()
    {
        Assert.Null(SfCoreLibraryLoader.LibraryPath(AssemblyDirectory, Architecture.Arm));
    }

    [SnowflakeFact]
    public void WithoutAnAssemblyDirectoryThereIsNoLibraryPath()
    {
        Assert.Null(SfCoreLibraryLoader.LibraryPath(null, Architecture.X64));
    }
}
#endif
