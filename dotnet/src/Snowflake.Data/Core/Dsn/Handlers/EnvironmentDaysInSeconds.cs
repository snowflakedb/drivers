using Snowflake.Data.Configuration;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Replaces a missing value with the number of seconds in an environment variable holding whole days, or with no value
/// when the variable is unset, negative, or above a maximum number of days.
/// </summary>
/// <remarks>
/// A value that is present is left unchanged, and the variable is not read. A negative number of days, or one above the
/// maximum, is logged as a warning.
/// </remarks>
internal sealed class EnvironmentDaysInSeconds : IDsnParamReadHandler<long?>
{
    /// <summary>The number of seconds in a day.</summary>
    internal const long SecondsPerDay = 24 * 60 * 60;

    private readonly EnvVar<int?> _envVar;
    private readonly IEnvironmentFacade _environment;

    /// <summary>The facade keeps the first value it reads for each variable, so repeated reads of it return that value.</summary>
    internal EnvironmentDaysInSeconds(EnvVar<int?> envVar, int maxDays, IEnvironmentFacade environment)
    {
        _envVar = envVar;
        MaxDays = maxDays;
        _environment = environment;
    }

    /// <summary>The environment variable this handler reads.</summary>
    internal EnvVar<int?> EnvVar => _envVar;

    /// <summary>The largest number of days accepted from the variable.</summary>
    internal int MaxDays { get; }

    public long? OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, long? read)
    {
        if (read is not null)
            return read;

        var days = _environment.GetNullableInt(_envVar);
        switch (days)
        {
            case null:
                return null;
            case < 0:
                context.Logger.NegativeEnvironmentVariableIgnored(_envVar.Name);
                return null;
            case { } value when value > MaxDays:
                context.Logger.EnvironmentVariableAboveMaximumIgnored(_envVar.Name, MaxDays);
                return null;
            default:
                return days * SecondsPerDay;
        }
    }

    /// <summary>Whether the variable holds a number of days this handler turns into a value.</summary>
    internal bool SuppliesValue() => _environment.GetNullableInt(_envVar) is { } days && days >= 0 && days <= MaxDays;
}
