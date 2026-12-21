#if NETFRAMEWORK
using System.Runtime.InteropServices;

namespace Snowflake.Data.Interop;

/// <summary>
/// Loads the sf_core.dll that matches the process architecture from <c>runtimes\win-&lt;arch&gt;\native</c> in the
/// driver's directory, where the package's build targets copy it, so the <c>DllImport</c> declarations bind to that
/// module by name. Without that file the declarations use their own search, which finds sf_core.dll in the driver's
/// directory.
/// </summary>
internal sealed class SfCoreLibraryLoader : ISfCoreLibraryLoader
{
    private const uint LoadWithAlteredSearchPath = 0x8;
    private static int _registered;

    internal static ISfCoreLibraryLoader Instance { get; } = new SfCoreLibraryLoader();

    public void Register()
    {
        if (Interlocked.Exchange(ref _registered, 1) == 1)
            return;

        var location = typeof(SfCoreLibraryLoader).Assembly.Location;
        var path = LibraryPath(string.IsNullOrEmpty(location) ? null : Path.GetDirectoryName(location), RuntimeInformation.ProcessArchitecture);
        if (path is not null && File.Exists(path))
            LoadLibraryEx(path, IntPtr.Zero, LoadWithAlteredSearchPath);
    }

    /// <returns>Null when there is no directory, or the architecture has no sf_core build.</returns>
    internal static string? LibraryPath(string? assemblyDirectory, Architecture architecture)
    {
        var runtimeIdentifier = architecture switch
        {
            Architecture.X86 => "win-x86",
            Architecture.X64 => "win-x64",
            Architecture.Arm64 => "win-arm64",
            _ => null,
        };
        return assemblyDirectory is null || runtimeIdentifier is null
            ? null
            : Path.Combine(assemblyDirectory, "runtimes", runtimeIdentifier, "native", "sf_core.dll");
    }

    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern IntPtr LoadLibraryEx(string fileName, IntPtr file, uint flags);
}
#endif
