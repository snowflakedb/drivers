using System.Diagnostics;
using System.Reflection;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core;

/// <summary>Facts about the driver and the process it runs in, read once per process.</summary>
internal static class DriverMetadata
{
    /// <summary>The driver name reported to Snowflake.</summary>
    internal const string DriverName = ".NET";

    /// <summary>The language runtime reported to Snowflake.</summary>
    internal static string LanguageRuntime { get; } = System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription;

    /// <summary>The driver version reported to Snowflake: the project's <c>Version</c>, such as <c>7.0.0-rc0</c>.</summary>
    internal static string DriverVersion { get; } = ReadDriverVersion();

    /// <summary>The version of the common language runtime the process runs on.</summary>
    internal static string LanguageVersion { get; } = Environment.Version.ToString();

    /// <summary>The name of the running process.</summary>
    internal static string ProcessName { get; } = ReadProcessName();

    /// <summary>The identity of the driver sent to sf_core when a connection opens.</summary>
    /// <remarks>Each call returns a new message, so a caller that changes it does not affect later connections.</remarks>
    internal static WrapperIdentity WrapperIdentity => new()
    {
        DriverName = DriverName,
        DriverVersion = DriverVersion,
        LanguageRuntime = LanguageRuntime,
        LanguageVersion = LanguageVersion,
    };

    /// <remarks>
    /// The SDK writes <c>Version</c> to <see cref="AssemblyInformationalVersionAttribute"/> and appends
    /// <c>+&lt;commit&gt;</c> when it knows the source revision; that build metadata is not part of the reported version.
    /// </remarks>
    private static string ReadDriverVersion()
    {
        var versionAttribute = typeof(DriverMetadata).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>();
        var informationalVersion = versionAttribute?.InformationalVersion ?? "unknown";
        return informationalVersion.Split('+')[0];
    }

    private static string ReadProcessName()
    {
        using var process = Process.GetCurrentProcess();
        return process.ProcessName;
    }
}
