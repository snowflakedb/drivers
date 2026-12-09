using System.Runtime.InteropServices;

namespace Snowflake.Data.Tests.Utilities;

/// <summary>
/// Sets an environment variable in dotnet's copy of the environment, which managed code reads, and in the native
/// process environment, which sf_core reads, and restores the previous value on dispose.
/// </summary>
/// <remarks>
/// On Unix, <see cref="Environment.SetEnvironmentVariable(string, string)"/> changes only dotnet's copy, so the native
/// value is set with <c>setenv</c>. <c>setenv</c> is not thread-safe: use this only from tests that do not run in
/// parallel with others.
/// </remarks>
public sealed class ProcessEnvironmentVariable : IDisposable
{
    private readonly string _name;
    private readonly string? _previous;

    private ProcessEnvironmentVariable(string name, string? value)
    {
        _name = name;
        _previous = Environment.GetEnvironmentVariable(name);
        Apply(name, value);
    }

    /// <summary>Sets <paramref name="name"/> to <paramref name="value"/>, or removes it when <paramref name="value"/> is <see langword="null"/>.</summary>
    public static ProcessEnvironmentVariable Set(string name, string? value) => new(name, value);

    public void Dispose() => Apply(_name, _previous);

    private static void Apply(string name, string? value)
    {
        Environment.SetEnvironmentVariable(name, value);
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
            return;

        var result = value is null ? NativeMethods.unsetenv(name) : NativeMethods.setenv(name, value, 1);
        if (result != 0)
            throw new InvalidOperationException($"Setting the native environment variable {name} failed with errno {Marshal.GetLastWin32Error()}.");
    }

    private static class NativeMethods
    {
        [DllImport("libc", SetLastError = true)]
        internal static extern int setenv(string name, string value, int overwrite);

        [DllImport("libc", SetLastError = true)]
        internal static extern int unsetenv(string name);
    }
}
