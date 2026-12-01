using System.Runtime.InteropServices;

namespace Snowflake.Data.Tests.Compatibility;

public static class NativeEnvironment
{
#if NETFRAMEWORK
    public static bool IsSupported => false;

    public static void Set(string name, string? value)
    {
    }

    public static string? Get(string name) => null;
#else
    public static bool IsSupported => !OperatingSystem.IsWindows();

    public static void Set(string name, string? value)
    {
        if (!IsSupported)
            return;

        var result = value is null ? Libc.UnsetEnv(name) : Libc.SetEnv(name, value, 1);
        if (result != 0)
            throw new InvalidOperationException($"Setting the native environment variable {name} failed with code {result}.");
    }

    public static string? Get(string name) => IsSupported ? Marshal.PtrToStringUTF8(Libc.GetEnv(name)) : null;

    private static class Libc
    {
        [DllImport("libc", EntryPoint = "setenv")]
        internal static extern int SetEnv(string name, string value, int overwrite);

        [DllImport("libc", EntryPoint = "unsetenv")]
        internal static extern int UnsetEnv(string name);

        [DllImport("libc", EntryPoint = "getenv")]
        internal static extern IntPtr GetEnv(string name);
    }
#endif
}
