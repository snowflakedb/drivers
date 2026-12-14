using System.Globalization;

namespace Snowflake.Data.Compatibility;

/// <summary>
/// The invariant <c>"R"</c> text of a <see cref="double"/> as .NET Core 3.0 and later write it: the shortest text that
/// parses back to the same value, with the sign of negative zero. The <c>"R"</c> text of .NET Framework can keep 17
/// digits and drops that sign, so on .NET Framework the text is <see cref="ShortestGeneralText"/>.
/// </summary>
internal static class DoubleFormatHelper
{
    private const double SmallestNormal = 2.2250738585072014e-308;
    private const int NormalDigits = 15;
    private const int MostDigits = 17;

    internal static string ToRoundTripString(double value)
    {
#if NETFRAMEWORK
        return ShortestGeneralText(value);
#else
        return value.ToString("R", CultureInfo.InvariantCulture);
#endif
    }

    /// <summary>
    /// The fewest <c>"G"</c> digits of <paramref name="value"/> that parse back to it on the running runtime, laid out
    /// as .NET Core 3.0 and later lay out <c>"R"</c>: an integer below 10^17 keeps all of its digits instead of an
    /// exponent, and negative zero is <c>-0</c>.
    /// </summary>
    internal static string ShortestGeneralText(double value)
    {
        if (value == 0d)
            return BitConverter.DoubleToInt64Bits(value) < 0 ? "-0" : "0";

        var fewest = Math.Abs(value) < SmallestNormal ? 1 : NormalDigits;
        for (var digits = fewest; digits <= MostDigits; digits++)
        {
            var text = value.ToString("G" + digits.ToString(CultureInfo.InvariantCulture), CultureInfo.InvariantCulture);
            if (double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var parsed) && parsed.Equals(value))
                return WithAllIntegerDigits(text);
        }

        return value.ToString("R", CultureInfo.InvariantCulture);
    }

    private static string WithAllIntegerDigits(string text)
    {
        var exponentAt = text.IndexOf('E');
        if (exponentAt < 0)
            return text;

        var exponent = int.Parse(text.Substring(exponentAt + 1), NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture);
        if (exponent < NormalDigits || exponent >= MostDigits)
            return text;

        var mantissa = text.Substring(0, exponentAt);
        var sign = mantissa.StartsWith("-", StringComparison.Ordinal) ? "-" : string.Empty;
        var digits = mantissa.TrimStart('-').Replace(".", string.Empty);
        return sign + digits.PadRight(exponent + 1, '0');
    }
}
