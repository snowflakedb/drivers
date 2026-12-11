using System.Diagnostics;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core;

/// <summary>Facts about the driver and the process it runs in, read once per process.</summary>
internal static class DriverMetadata
{
    /// <summary>The driver name reported to Snowflake.</summary>
    internal const string DriverName = ".NET";

    /// <summary>The driver version reported to Snowflake.</summary>
    internal const string DriverVersion = "7.0.0-rc0";

    /// <summary>The language runtime reported to Snowflake.</summary>
    internal const string LanguageRuntime = ".NET";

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

    private static string ReadProcessName()
    {
        using var process = Process.GetCurrentProcess();
        return process.ProcessName;
    }
}
