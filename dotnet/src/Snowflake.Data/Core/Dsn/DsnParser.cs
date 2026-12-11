using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.Text.RegularExpressions;

namespace Snowflake.Data.Core.Dsn;

/// <summary>Parses and formats the value types of connection-string parameters.</summary>
/// <remarks>
/// <list type="bullet">
/// <item><see cref="string"/>: the value as written.</item>
/// <item><see cref="int"/> and <see cref="long"/>: a decimal integer with optional surrounding whitespace and sign.</item>
/// <item><see cref="Nullable{T}"/> of <see cref="int"/> or <see cref="long"/>: parsed like the integer; an absent value is <see langword="null"/> rather than a parse failure.</item>
/// <item>
/// <see cref="bool"/>: <c>true</c>, <c>1</c> or <c>on</c>, and <c>false</c>, <c>0</c> or <c>off</c>, in any casing and
/// with optional surrounding whitespace; the tokens sf_core accepts for its own boolean settings.
/// </item>
/// <item>
/// <see cref="TimeSpan"/>: a whole number of milliseconds (<c>ms</c>), seconds (<c>s</c> or no unit), or minutes
/// (<c>m</c>), with the unit in any casing. A negative number is <see cref="Timeout.InfiniteTimeSpan"/>.
/// </item>
/// <item>An enum: a defined member, by name in any casing or by number.</item>
/// </list>
/// </remarks>
internal sealed class DsnParser
{
    private static readonly Regex TimeoutFormat = new(@"^(-)?[0-9]{1,10}[mM]?[sS]?$", RegexOptions.CultureInvariant);

    private DsnParser()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static DsnParser Instance { get; } = new();

    /// <summary>Parses a non-empty <paramref name="raw"/> value as <typeparamref name="T"/>.</summary>
    /// <typeparam name="T"><see cref="string"/>, <see cref="int"/>, <see cref="long"/>, <see cref="bool"/>, <see cref="TimeSpan"/>, a nullable <see cref="int"/>, <see cref="long"/> or <see cref="bool"/>, or an enum.</typeparam>
    /// <returns><see langword="false"/> when <paramref name="raw"/> is not a valid value.</returns>
    /// <exception cref="NotSupportedException">Thrown when <typeparamref name="T"/> is not one of the supported types.</exception>
    internal bool TryParse<T>(string raw, [MaybeNullWhen(false)] out T value)
    {
        value = default;
        if (typeof(T) == typeof(string))
            return Box(TryParse(raw, out string text), text, out value);

        if (typeof(T) == typeof(int) || typeof(T) == typeof(int?))
            return Box(TryParse(raw, out int number), number, out value);

        if (typeof(T) == typeof(long) || typeof(T) == typeof(long?))
            return Box(TryParse(raw, out long wide), wide, out value);

        if (typeof(T) == typeof(bool) || typeof(T) == typeof(bool?))
            return Box(TryParse(raw, out bool flag), flag, out value);

        if (typeof(T) == typeof(TimeSpan))
            return Box(TryParse(raw, out TimeSpan timeout), timeout, out value);

        if (typeof(T).IsEnum)
            return TryParseEnum(raw, out value);

        throw new NotSupportedException($"Connection string parameters of type {typeof(T).Name} are not supported.");
    }

    /// <summary>Formats <paramref name="value"/> as text that <see cref="TryParse{T}"/> reads back.</summary>
    /// <exception cref="NotSupportedException">Thrown when <typeparamref name="T"/> is not one of the supported types.</exception>
    internal string Format<T>(T value) =>
        value switch
        {
            string text => Format(text),
            int number => Format(number),
            long wide => Format(wide),
            bool flag => Format(flag),
            TimeSpan timeout => Format(timeout),
            Enum member => member.ToString(),
            _ => throw new NotSupportedException($"Connection string parameters of type {typeof(T).Name} are not supported."),
        };

    /// <summary>Formats <paramref name="value"/> as sf_core reads it.</summary>
    /// <remarks>
    /// Same as <see cref="Format{T}"/>, except for a <see cref="TimeSpan"/>: sf_core reads a timeout as a whole number of
    /// seconds today, where zero means no limit, so <see cref="Timeout.InfiniteTimeSpan"/> is written as <c>0</c> and a
    /// finite timeout is rounded up to whole seconds.
    /// </remarks>
    /// <exception cref="NotSupportedException">Thrown when <typeparamref name="T"/> is not one of the supported types.</exception>
    internal string FormatForCore<T>(T value) =>
        value switch
        {
            TimeSpan timeout when timeout == Timeout.InfiniteTimeSpan => "0",
            TimeSpan timeout => ((long)Math.Ceiling(timeout.TotalSeconds)).ToString(CultureInfo.InvariantCulture),
            _ => Format(value),
        };

    private static bool TryParse(string raw, out string value)
    {
        value = raw;
        return true;
    }

    private static string Format(string value) => value;

    private static bool TryParse(string raw, out int value) =>
        int.TryParse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture, out value);

    private static string Format(int value) => value.ToString(CultureInfo.InvariantCulture);

    private static bool TryParse(string raw, out long value) =>
        long.TryParse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture, out value);

    private static string Format(long value) => value.ToString(CultureInfo.InvariantCulture);

    private static bool TryParse(string raw, out bool value)
    {
        switch (raw.Trim().ToLowerInvariant())
        {
            case "true" or "1" or "on":
                value = true;
                return true;
            case "false" or "0" or "off":
                value = false;
                return true;
            default:
                value = false;
                return false;
        }
    }

    private static string Format(bool value) => value ? "true" : "false";

    private static bool TryParse(string raw, out TimeSpan value)
    {
        value = TimeSpan.Zero;
        if (!TimeoutFormat.IsMatch(raw))
            return false;

        var unitStart = raw.Length;
        while (unitStart > 0 && !char.IsDigit(raw[unitStart - 1]))
            unitStart--;

        if (!int.TryParse(raw.Substring(0, unitStart), NumberStyles.Integer, CultureInfo.InvariantCulture, out var numeric))
            return false;

        if (numeric < 0)
        {
            value = Timeout.InfiniteTimeSpan;
            return true;
        }

        TimeSpan? parsed = raw.Substring(unitStart).ToLowerInvariant() switch
        {
            "" or "s" => TimeSpan.FromSeconds(numeric),
            "ms" => TimeSpan.FromMilliseconds(numeric),
            "m" => TimeSpan.FromMinutes(numeric),
            _ => null,
        };
        value = parsed.GetValueOrDefault();
        return parsed.HasValue;
    }

    /// <remarks>
    /// A finite timeout is written in whole seconds when it is one, otherwise in whole milliseconds, and
    /// <see cref="Timeout.InfiniteTimeSpan"/> as <c>-1</c>.
    /// </remarks>
    private static string Format(TimeSpan value)
    {
        if (value == Timeout.InfiniteTimeSpan)
            return "-1";

        return value.Ticks % TimeSpan.TicksPerSecond == 0
            ? ((long)value.TotalSeconds).ToString(CultureInfo.InvariantCulture)
            : ((long)value.TotalMilliseconds).ToString(CultureInfo.InvariantCulture) + "ms";
    }

    private static bool Box<T, TParsed>(bool parsed, TParsed result, [MaybeNullWhen(false)] out T value)
    {
        value = parsed ? (T)(object)result! : default;
        return parsed;
    }

    private static bool TryParseEnum<T>(string raw, [MaybeNullWhen(false)] out T value)
    {
        value = default;
        var text = raw.Trim();

        var numeric = long.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var number);
        foreach (var (name, memberNumber, member) in EnumMembers<T>.All)
        {
            if (!name.Equals(text, StringComparison.OrdinalIgnoreCase) && !(numeric && memberNumber == number))
                continue;

            value = (T)member;
            return true;
        }

        return false;
    }

    private static class EnumMembers<T>
    {
        internal static readonly (string Name, long Number, object Member)[] All =
            Enum.GetNames(typeof(T)).Select(name =>
            {
                var member = Enum.Parse(typeof(T), name);
                return (name, Convert.ToInt64(member, CultureInfo.InvariantCulture), member);
            }).ToArray();
    }
}
