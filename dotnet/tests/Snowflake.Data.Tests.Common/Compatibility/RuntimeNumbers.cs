using System.Globalization;

namespace Snowflake.Data.Tests.Compatibility;

/// <summary>
/// Number parsing and formatting that differ between .NET Framework and .NET Core 3.0 and later, probed on the
/// running runtime.
/// </summary>
public static class RuntimeNumbers
{
    private static readonly double NegativeZero = BitConverter.Int64BitsToDouble(long.MinValue);

    /// <summary>
    /// True when parsing a finite text past the range of <see cref="float"/> or <see cref="double"/> throws
    /// <see cref="OverflowException"/>, as on .NET Framework, rather than returning an infinity.
    /// </summary>
    public static bool ParseOverflowThrows { get; } =
        !float.TryParse("1e300", NumberStyles.Float, CultureInfo.InvariantCulture, out _);

    /// <summary>
    /// True when the invariant <c>"R"</c> text of a <see cref="double"/> is the shortest text that parses back to it,
    /// with the sign of negative zero, as on .NET Core 3.0 and later.
    /// </summary>
    public static bool RoundTripFormatIsShortest { get; } =
        Math.PI.ToString("R", CultureInfo.InvariantCulture) == "3.141592653589793"
        && NegativeZero.ToString("R", CultureInfo.InvariantCulture) == "-0";

    /// <summary>
    /// True when the invariant <c>"F"</c> text of a <see cref="double"/> has every digit of its exact binary value,
    /// rounded half to even, as on .NET Core 3.0 and later. .NET Framework keeps 15 significant digits.
    /// </summary>
    public static bool FixedFormatIsExact { get; } =
        1e23.ToString("F0", CultureInfo.InvariantCulture) == "99999999999999991611392"
        && 0.125.ToString("F2", CultureInfo.InvariantCulture) == "0.12";

    /// <summary>
    /// True when the default text of a <see cref="float"/> is the shortest text that parses back to it, as on
    /// .NET Core 3.0 and later. .NET Framework writes seven significant digits and switches to an exponent past them.
    /// </summary>
    public static bool SingleTextIsShortest { get; } =
        16777216f.ToString(CultureInfo.InvariantCulture) == "16777216";

    /// <summary>
    /// The text of negative zero in <paramref name="culture"/>: the culture's negative sign and <c>0</c> where the
    /// runtime keeps the sign of zero, and <c>0</c> on .NET Framework, which drops it.
    /// </summary>
    public static string NegativeZeroText(CultureInfo culture) =>
        NegativeZero.ToString(CultureInfo.InvariantCulture) == "-0" ? culture.NumberFormat.NegativeSign + "0" : "0";
}
