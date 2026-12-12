using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Configuration;

namespace Snowflake.Data.Interfaces;

/// <summary>Reads the process environment: environment variables, special folders and the execution directory.</summary>
/// <remarks>
/// Each <see cref="EnvVar{T}"/> getter keeps the first result for a variable name for the life of the facade, so a
/// later change to the environment does not apply, and two <see cref="EnvVar{T}"/> declarations must not share a name.
/// An unset or empty variable, a value that does not parse, and a failure to read the variable all give
/// <see cref="EnvVar{T}.DefaultValue"/>. An empty variable read with <see cref="EnvVarParseMode.Presence"/> counts as set.
/// </remarks>
// TODO(SNOW-4534239): GetBool, GetInt, GetNullableLong, GetTimeSpan, GetString, GetFolderPath and TryGetExecutionDirectory have no production caller yet; the environment-variable milestones that follow use them.
internal interface IEnvironmentFacade
{
    /// <summary>
    /// Reads <paramref name="envVar"/> as <c>true</c> or <c>1</c>, or as <c>false</c> or <c>0</c>, ignoring case and
    /// surrounding whitespace. With <see cref="EnvVarParseMode.Presence"/>, any value reads as <c>true</c>;
    /// <see cref="EnvVarParseMode.TrueOrOne"/> and <see cref="EnvVarParseMode.BoolToken"/> apply the sf_core rules
    /// described on those modes.
    /// </summary>
    bool GetBool(EnvVar<bool> envVar);

    /// <summary>Reads <paramref name="envVar"/> as an integer in the invariant culture.</summary>
    int GetInt(EnvVar<int> envVar);

    /// <summary>Reads <paramref name="envVar"/> as an integer in the invariant culture.</summary>
    int? GetNullableInt(EnvVar<int?> envVar);

    /// <summary>Reads <paramref name="envVar"/> as a 64-bit integer in the invariant culture.</summary>
    long? GetNullableLong(EnvVar<long?> envVar);

    /// <summary>
    /// Reads <paramref name="envVar"/> as a whole number of seconds for <see cref="EnvVarParseMode.FromSeconds"/>, or as
    /// a <see cref="TimeSpan"/> in the invariant culture for <see cref="EnvVarParseMode.Default"/>.
    /// </summary>
    TimeSpan GetTimeSpan(EnvVar<TimeSpan> envVar);

    /// <summary>Reads <paramref name="envVar"/> as written.</summary>
    string? GetString(EnvVar<string?> envVar);

    /// <summary>Gets the path of <paramref name="folder"/>; not cached.</summary>
    string GetFolderPath(Environment.SpecialFolder folder);

    /// <summary>Gets the directory of the executable that started the process; not cached.</summary>
    /// <returns><see langword="false"/>, with a warning logged, when the directory cannot be determined.</returns>
    bool TryGetExecutionDirectory([NotNullWhen(true)] out string? executionDirectory);
}
