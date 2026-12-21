using System.Reflection;

namespace Snowflake.Data.Tests.Unit.Core;

/// <summary>The <c>SfDriverVersion</c> MSBuild property the driver project builds with, such as <c>7.0.0-rc0</c>.</summary>
internal static class ProjectVersion
{
    internal static string Value { get; } = typeof(ProjectVersion).Assembly
        .GetCustomAttributes<AssemblyMetadataAttribute>()
        .Single(attribute => attribute.Key == "SfDriverVersion")
        .Value!;

    /// <summary>The text after the first <c>-</c>, such as <c>rc0</c>; empty for a release version.</summary>
    internal static string PrereleaseSuffix(string version)
    {
        var separator = version.IndexOf('-');
        return separator < 0 ? string.Empty : version.Substring(separator + 1);
    }
}
