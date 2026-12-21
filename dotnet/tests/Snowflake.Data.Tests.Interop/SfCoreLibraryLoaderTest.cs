#if !NETFRAMEWORK
using System.Reflection;
using Snowflake.Data.Interop;

namespace Snowflake.Data.Tests.Interop;

/// <summary>
/// <see cref="SfCoreLibraryLoader.ResolveLibrary(string, string?)"/> against copies of the stub library named as sf_core.
/// </summary>
/// <remarks>
/// The tests change <c>SF_CORE_LIB_PATH</c> and the working directory, which are process-wide; the Interop collection
/// runs its tests one at a time, and every test restores both.
/// </remarks>
[Collection("Interop")]
[Trait("Category", "Interop")]
public sealed class SfCoreLibraryLoaderTest : IDisposable
{
    private const string SfCoreLibPath = "SF_CORE_LIB_PATH";

    private readonly string? _previousLibPath = Environment.GetEnvironmentVariable(SfCoreLibPath);
    private readonly string _previousDirectory = Directory.GetCurrentDirectory();
    private readonly string _libraryDirectory = Path.Combine(Path.GetTempPath(), $"sf_core_loader_{Guid.NewGuid():N}");
    private readonly string _emptyDirectory = Path.Combine(Path.GetTempPath(), $"sf_core_loader_empty_{Guid.NewGuid():N}");
    private readonly string _assemblyDirectory = Path.Combine(Path.GetTempPath(), $"sf_core_loader_assembly_{Guid.NewGuid():N}");
    private readonly string _libraryPath;
    private readonly string _assemblyDirectoryLibraryPath;
    private readonly List<nint> _loaded = [];

    public SfCoreLibraryLoaderTest()
    {
        Directory.CreateDirectory(_libraryDirectory);
        Directory.CreateDirectory(_emptyDirectory);
        Directory.CreateDirectory(_assemblyDirectory);
        _libraryPath = Path.Combine(_libraryDirectory, SfCoreFileName());
        _assemblyDirectoryLibraryPath = Path.Combine(_assemblyDirectory, SfCoreFileName());
        File.Copy(_previousLibPath!, _libraryPath);
        File.Copy(_previousLibPath!, _assemblyDirectoryLibraryPath);
    }

    public void Dispose()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _previousLibPath);
        Directory.SetCurrentDirectory(_previousDirectory);
        foreach (var handle in _loaded)
            NativeLibrary.Free(handle);
        Directory.Delete(_libraryDirectory, recursive: true);
        Directory.Delete(_emptyDirectory, recursive: true);
        Directory.Delete(_assemblyDirectory, recursive: true);
    }

    [SnowflakeFact]
    public void ALibraryOtherThanSfCoreIsLeftToTheDefaultSearch()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _libraryPath);

        Assert.Equal(nint.Zero, Resolve("sf_core_stub", _libraryDirectory));
    }

    [SnowflakeFact]
    public void AnEnvironmentVariableNamingTheLibraryFileLoadsThatFile()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _libraryPath);

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _emptyDirectory));
    }

    [SnowflakeFact]
    public void AnEnvironmentVariableNamingADirectoryLoadsThePlatformNamedLibraryInIt()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _libraryDirectory);

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _emptyDirectory));
    }

    [SnowflakeFact]
    public void WithoutTheEnvironmentVariableTheLibraryInTheAssemblyDirectoryIsLoaded()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, null);

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _libraryDirectory));
    }

    [SnowflakeFact]
    public void AnEnvironmentVariableNamingAMissingPathFallsBackToTheAssemblyDirectory()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, Path.Combine(_emptyDirectory, "missing"));

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _libraryDirectory));
    }

    [SnowflakeFact]
    public void AnEnvironmentVariableNamingADirectoryWithoutTheLibraryFallsBackToTheAssemblyDirectory()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _emptyDirectory);

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _libraryDirectory));
    }

    [SnowflakeFact]
    public void EnvironmentVariablePrecedesAssemblyDirectory()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _libraryPath);

        AssertLoadedFrom(_libraryPath, Resolve("sf_core", _assemblyDirectory));
    }

    [SnowflakeFact]
    public void EnvironmentVariableNamingUnloadableFileFallsBackToAssemblyDirectory()
    {
        var unloadable = Path.Combine(_emptyDirectory, SfCoreFileName());
        File.WriteAllText(unloadable, "not a native library");
        Environment.SetEnvironmentVariable(SfCoreLibPath, unloadable);

        AssertLoadedFrom(_assemblyDirectoryLibraryPath, Resolve("sf_core", _assemblyDirectory));
    }

    [SnowflakeFact]
    public void ALibraryFoundNowhereIsLeftToTheDefaultSearch()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, _emptyDirectory);

        Assert.Equal(nint.Zero, Resolve("sf_core", _emptyDirectory));
    }

    [SnowflakeFact]
    public void TheWorkingDirectoryIsNotSearched()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, null);
        Directory.SetCurrentDirectory(_libraryDirectory);

        Assert.Equal(nint.Zero, Resolve("sf_core", _emptyDirectory));
    }

    [SnowflakeFact]
    public void WithoutAnAssemblyDirectoryTheLibraryIsLeftToTheDefaultSearch()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, null);
        Directory.SetCurrentDirectory(_libraryDirectory);

        Assert.Equal(nint.Zero, Resolve("sf_core", assemblyDirectory: null));
    }

    [SnowflakeFact]
    public void TheResolverSearchesTheDirectoryOfTheImportingAssembly()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, null);

        AssertLoadedFrom(_libraryPath, Track(SfCoreLibraryLoader.ResolveLibrary("sf_core", new LocatedAssembly(Path.Combine(_libraryDirectory, "Snowflake.Data.dll")), null)));
    }

    [SnowflakeFact]
    public void TheResolverSkipsTheAssemblyDirectoryOfASingleFileApp()
    {
        Environment.SetEnvironmentVariable(SfCoreLibPath, null);
        Directory.SetCurrentDirectory(_libraryDirectory);

        Assert.Equal(nint.Zero, Track(SfCoreLibraryLoader.ResolveLibrary("sf_core", new LocatedAssembly(string.Empty), null)));
    }

    private nint Resolve(string libraryName, string? assemblyDirectory) =>
        Track(SfCoreLibraryLoader.ResolveLibrary(libraryName, assemblyDirectory));

    private nint Track(nint handle)
    {
        if (handle != nint.Zero)
            _loaded.Add(handle);
        return handle;
    }
    private static void AssertLoadedFrom(string path, nint handle)
    {
        Assert.NotEqual(nint.Zero, handle);
        Assert.True(NativeLibrary.TryLoad(path, out var expected));
        try
        {
            Assert.Equal(expected, handle);
        }
        finally
        {
            NativeLibrary.Free(expected);
        }
    }

    private static string SfCoreFileName()
    {
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
            return "sf_core.dll";

        if (RuntimeInformation.IsOSPlatform(OSPlatform.OSX))
            return "libsf_core.dylib";

        return "libsf_core.so";
    }

    private sealed class LocatedAssembly : Assembly
    {
        public LocatedAssembly(string location)
        {
            Location = location;
        }

        public override string Location { get; }
    }
}
#endif
