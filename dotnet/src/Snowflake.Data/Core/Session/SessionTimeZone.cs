using Microsoft.Extensions.Logging;
using TimeZoneConverter;

namespace Snowflake.Data.Core.Session;

/// <summary>
/// Resolves the session's TIMEZONE parameter, which TIMESTAMP_LTZ values are read in when the connection
/// sets <see cref="Dsn.DsnParamsRegistry.HonorSessionTimezone"/>.
/// </summary>
internal static class SessionTimeZone
{
    internal const string ParameterName = "TIMEZONE";

    /// <summary>
    /// The time zone named by <paramref name="name"/>, an IANA or Windows time zone id such as
    /// <c>America/Los_Angeles</c>. A missing, empty or unknown name is the machine's local time zone.
    /// </summary>
    internal static TimeZoneInfo Resolve(string? name, ILogger logger)
    {
        if (string.IsNullOrWhiteSpace(name))
            return TimeZoneInfo.Local;

        if (TZConvert.TryGetTimeZoneInfo(name!.Trim(), out var timeZone))
            return timeZone;

        logger.LogWarning("Session timezone '{TimeZone}' not found, falling back to local time", name);
        return TimeZoneInfo.Local;
    }
}
