using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Logging;

/// <summary>Log events for reading the process environment.</summary>
internal static partial class EnvironmentLog
{
    private const int EventIdBase = 3000;

    /// <summary>An environment variable is unset or empty, so its default is used.</summary>
    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Debug,
        Message = "Did not retrieve value from {EnvVarName}. Using default value: {EnvVarDefaultValue}")]
    internal static partial void EnvironmentVariableUnsetUsesDefault(this ILogger logger, string envVarName, object? envVarDefaultValue);

    /// <summary>Reading an environment variable failed, so its default is used.</summary>
    [LoggerMessage(EventId = EventIdBase + 2, Level = LogLevel.Error,
        Message = "Error when reading {EnvVarName}. Using default value: {EnvVarDefaultValue}")]
    internal static partial void EnvironmentVariableReadFailedUsesDefault(this ILogger logger, Exception exception, string envVarName, object? envVarDefaultValue);

    /// <summary>An environment variable does not parse, so its default is used.</summary>
    [LoggerMessage(EventId = EventIdBase + 3, Level = LogLevel.Warning,
        Message = "Provided value {EnvVarName} cannot be parsed properly! Using default value: {EnvVarDefaultValue}")]
    internal static partial void EnvironmentVariableUnparsedUsesDefault(this ILogger logger, string envVarName, object? envVarDefaultValue);

    /// <summary>The directory of the executable cannot be determined, so no execution directory is available.</summary>
    [LoggerMessage(EventId = EventIdBase + 4, Level = LogLevel.Warning,
        Message = "Could not determine the directory of the executable")]
    internal static partial void ExecutionDirectoryUnknown(this ILogger logger);

    /// <summary>An environment variable that must not be negative is negative, so it is not sent to sf_core.</summary>
    [LoggerMessage(EventId = EventIdBase + 5, Level = LogLevel.Warning,
        Message = "Environment variable {EnvVarName} is negative and is ignored")]
    internal static partial void NegativeEnvironmentVariableIgnored(this ILogger logger, string envVarName);

    /// <summary>An environment variable is above the largest value accepted from it, so it is not sent to sf_core.</summary>
    [LoggerMessage(EventId = EventIdBase + 6, Level = LogLevel.Warning,
        Message = "Environment variable {EnvVarName} is above the maximum of {Maximum} and is ignored")]
    internal static partial void EnvironmentVariableAboveMaximumIgnored(this ILogger logger, string envVarName, int maximum);
}
