using System.Collections.Concurrent;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Configuration;

internal sealed class EnvironmentFacade : IEnvironmentFacade
{
    private readonly ILogger _logger;
    private readonly Func<string, string?> _readVariable;
    private readonly Func<string[]> _getCommandLineArgs;
    private readonly ConcurrentDictionary<(string Name, Type Type, EnvVarParseMode ParseMode), object?> _cache = new();

    internal EnvironmentFacade()
        : this(LoggerProvider.GetLogger<EnvironmentFacade>(), Environment.GetEnvironmentVariable, Environment.GetCommandLineArgs)
    {
    }

    /// <summary>Creates a facade that logs to <paramref name="logger"/> and reads through the given functions.</summary>
    internal EnvironmentFacade(ILogger logger, Func<string, string?> readVariable, Func<string[]> getCommandLineArgs)
    {
        _logger = logger;
        _readVariable = readVariable;
        _getCommandLineArgs = getCommandLineArgs;
    }

    internal static IEnvironmentFacade Instance { get; } = new EnvironmentFacade();

    public bool GetBool(EnvVar<bool> envVar)
    {
        var result = Extract(envVar, s =>
        {
            switch (envVar.ParseMode)
            {
                case EnvVarParseMode.Presence:
                    return (true, true);
                case EnvVarParseMode.TrueOrOne:
                    return (true, string.Equals(s, "true", StringComparison.OrdinalIgnoreCase) || string.Equals(s, "1", StringComparison.Ordinal));
                case EnvVarParseMode.BoolToken:
                    return ParseBoolToken(s);
            }

            var trimmed = s.Trim();
            if (string.Equals(trimmed, "1", StringComparison.Ordinal))
                return (true, true);
            if (string.Equals(trimmed, "0", StringComparison.Ordinal))
                return (true, false);

            var parseResult = bool.TryParse(trimmed, out var parsed);
            return (parseResult, parsed);
        });
        return result;
    }

    public int GetInt(EnvVar<int> envVar)
    {
        var result = Extract(envVar, s =>
        {
            var parseResult = int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var parsed);
            return (parseResult, parsed);
        });
        return result;
    }

    public int? GetNullableInt(EnvVar<int?> envVar)
    {
        var result = Extract(envVar, s =>
        {
            var parseResult = int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var parsed);
            return (parseResult, parsed);
        });
        return result;
    }

    public long? GetNullableLong(EnvVar<long?> envVar)
    {
        var result = Extract(envVar, s =>
        {
            var parseResult = long.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var parsed);
            return (parseResult, parsed);
        });
        return result;
    }

    public TimeSpan GetTimeSpan(EnvVar<TimeSpan> envVar)
    {
        var result = Extract(envVar, s =>
        {
            return envVar.ParseMode switch
            {
                EnvVarParseMode.FromSeconds => int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var parsed)
                    ? (true, TimeSpan.FromSeconds(parsed))
                    : (false, TimeSpan.Zero),
                EnvVarParseMode.Default => TimeSpan.TryParse(s, CultureInfo.InvariantCulture, out var parsed)
                    ? (true, parsed)
                    : (false, TimeSpan.Zero),
                _ => (false, TimeSpan.Zero)
            };
        });
        return result;
    }

    public string? GetString(EnvVar<string?> envVar)
    {
        var result = Extract(envVar, s => (true, s));
        return result;
    }

    public string GetFolderPath(Environment.SpecialFolder folder) => Environment.GetFolderPath(folder);

    public bool TryGetExecutionDirectory([NotNullWhen(true)] out string? executionDirectory)
    {
        executionDirectory = null;
        var commandLineArgs = _getCommandLineArgs();

        if (commandLineArgs.Length == 0)
            return false;

        var executablePath = commandLineArgs[0];
        executionDirectory = string.IsNullOrEmpty(executablePath) ? null : Path.GetDirectoryName(executablePath);
        if (executionDirectory != null && !string.IsNullOrEmpty(executionDirectory))
            return true;

        _logger.ExecutionDirectoryUnknown();
        return false;
    }

    private static (bool IsSuccess, bool Parsed) ParseBoolToken(string value)
    {
        if (IsAnyOf(value, "true", "1", "yes", "on"))
            return (true, true);
        if (IsAnyOf(value, "false", "0", "no", "off"))
            return (true, false);
        return (false, false);
    }

    private static bool IsAnyOf(string value, params string[] tokens) =>
        Array.Exists(tokens, token => string.Equals(value, token, StringComparison.OrdinalIgnoreCase));

    private T Extract<T>(EnvVar<T> envVar, Func<string, (bool IsSuccess, T Parsed)> extractor) =>
        (T)_cache.GetOrAdd((envVar.Name, typeof(T), envVar.ParseMode), _ => ReadAndParse(envVar, extractor))!;

    private T ReadAndParse<T>(EnvVar<T> envVar, Func<string, (bool IsSuccess, T Parsed)> extractor)
    {
        (bool IsSuccess, T Parsed) result;
        try
        {
            var value = _readVariable(envVar.Name);
            if (value is null || (value.Length == 0 && envVar.ParseMode != EnvVarParseMode.Presence))
            {
                _logger.EnvironmentVariableUnsetUsesDefault(envVar.Name, envVar.DefaultValue);
                return envVar.DefaultValue;
            }

            result = extractor.Invoke(value);
        }
        catch (Exception ex)
        {
            _logger.EnvironmentVariableReadFailedUsesDefault(ex, envVar.Name, envVar.DefaultValue);
            return envVar.DefaultValue;
        }

        if (result.IsSuccess)
            return result.Parsed;

        _logger.EnvironmentVariableUnparsedUsesDefault(envVar.Name, envVar.DefaultValue);
        return envVar.DefaultValue;
    }
}
