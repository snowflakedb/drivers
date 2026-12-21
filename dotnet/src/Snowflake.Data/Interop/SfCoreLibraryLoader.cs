#if !NETFRAMEWORK
using System.Reflection;
using System.Runtime.InteropServices;

namespace Snowflake.Data.Interop;

/// <summary>
/// Registers a custom DLL import resolver that locates the sf_core native library.
/// Resolution order:
///   1. SF_CORE_LIB_PATH environment variable (explicit path to directory or file)
///   2. The directory of the assembly that imports sf_core
///   3. Default OS search (LD_LIBRARY_PATH, DYLD_LIBRARY_PATH, PATH, etc.)
/// </summary>
internal class SfCoreLibraryLoader : ISfCoreLibraryLoader
{
    private const string SFCore = "sf_core";
    private static int _registered;

    internal static ISfCoreLibraryLoader Instance { get; } = new SfCoreLibraryLoader();

    public void Register()
    {
        if (Interlocked.Exchange(ref _registered, 1) == 1)
            return;

        NativeLibrary.SetDllImportResolver(typeof(SfCoreLibraryLoader).Assembly, ResolveLibrary);
    }

    /// <summary>
    /// The <see cref="DllImportResolver"/> <see cref="Register"/> installs: loads sf_core in the resolution order above.
    /// </summary>
    /// <returns>The loaded library's handle; zero for any other library, or when sf_core is not found, so the runtime falls back to its default search.</returns>
    internal static nint ResolveLibrary(string libraryName, Assembly assembly, DllImportSearchPath? searchPath) =>
        ResolveLibrary(libraryName, AssemblyDirectory(assembly));

    internal static nint ResolveLibrary(string libraryName, string? assemblyDirectory)
    {
        if (libraryName != SFCore)
            return nint.Zero;

        if (TryResolveFromEnvVar(out var resolveLibrary))
            return resolveLibrary;

        if (assemblyDirectory is not null && TryResolveFromPath(assemblyDirectory, out resolveLibrary))
            return resolveLibrary;

        return nint.Zero;
    }

    /// <remarks>An assembly bundled in a single-file app has an empty <see cref="Assembly.Location"/>.</remarks>
    private static string? AssemblyDirectory(Assembly assembly) =>
        string.IsNullOrEmpty(assembly.Location) ? null : Path.GetDirectoryName(assembly.Location);

    private static bool TryResolveFromEnvVar(out nint resolveLibrary)
    {
        resolveLibrary = nint.Zero;
        var envPath = Environment.GetEnvironmentVariable("SF_CORE_LIB_PATH");

        return !string.IsNullOrEmpty(envPath) && TryResolveFromPath(envPath, out resolveLibrary);
    }

    private static bool TryResolveFromPath(string path, out nint resolved)
    {
        resolved = nint.Zero;
        string fullPath;

        if (File.Exists(path))
        {
            fullPath = path;
        }
        else if (Directory.Exists(path))
        {
            fullPath = Path.Combine(path, PlatformLibraryName());
        }
        else
            return false;

        return NativeLibrary.TryLoad(fullPath, out resolved);
    }

    private static string PlatformLibraryName()
    {
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
            return $"{SFCore}.dll";

        if (RuntimeInformation.IsOSPlatform(OSPlatform.OSX))
            return $"lib{SFCore}.dylib";

        if (RuntimeInformation.IsOSPlatform(OSPlatform.Linux))
            return $"lib{SFCore}.so";

        throw new PlatformNotSupportedException("Unknown platform!");
    }
}
#endif
