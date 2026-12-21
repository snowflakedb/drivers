using System.Globalization;
using System.Numerics;
using System.Text;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// The invariant text C <c>printf("%f")</c> writes for a <see cref="float"/> widened to <see cref="double"/>:
/// an optional minus sign, every integer digit, a point, and six decimals rounded half to even from the exact
/// binary value. Snowflake writes the elements of a VECTOR(FLOAT) value this way in a JSON result.
/// </summary>
/// <remarks>
/// The digits come from integer arithmetic on the binary value, so they are the same on every runtime;
/// <c>ToString("F6")</c> keeps only 15 significant digits on .NET Framework.
/// </remarks>
internal static class SixDecimalFormat
{
    private const ulong Scale = 1_000_000;
    private const int DoubleFractionBits = 52;
    private const int DoubleExponentBias = 1075;
    private const int UnusedFractionBits = 29;
    private const int LargestExactShift = 40;
    private const int SmallestZeroShift = 45;

    /// <summary>Appends the six-decimal text of <paramref name="value"/>. NaN and the infinities append <c>NaN</c>, <c>Infinity</c> and <c>-Infinity</c>.</summary>
    internal static void Append(StringBuilder text, float value)
    {
        if (float.IsNaN(value))
        {
            text.Append("NaN");
            return;
        }

        if (float.IsInfinity(value))
        {
            text.Append(value > 0 ? "Infinity" : "-Infinity");
            return;
        }

        var (negative, mantissa, exponent) = Decompose(value);
        if (negative)
            text.Append('-');

        if (exponent >= 0)
        {
            AppendInteger(text, mantissa, exponent);
            text.Append(".000000");
            return;
        }

        var micros = RoundedMicros(mantissa, -exponent);
        InvariantDigits.Append(text, micros / Scale, minimumDigits: 1);
        text.Append('.');
        InvariantDigits.Append(text, micros % Scale, minimumDigits: 6);
    }

    /// <summary>
    /// The <see cref="double"/> nearest to the six-decimal text of <paramref name="value"/>. NaN and the infinities
    /// pass through.
    /// </summary>
    internal static double Value(float value)
    {
        if (float.IsNaN(value) || float.IsInfinity(value))
            return value;

        var (negative, mantissa, exponent) = Decompose(value);
        if (exponent >= 0)
            return value;

        var magnitude = RoundedMicros(mantissa, -exponent) / (double)Scale;
        return negative ? -magnitude : magnitude;
    }

    /// <summary>
    /// The value as <c>mantissa * 2^exponent</c> with a mantissa below <c>2^24</c>, and its sign, which is set for
    /// negative zero.
    /// </summary>
    private static (bool Negative, ulong Mantissa, int Exponent) Decompose(float value)
    {
        var bits = BitConverter.DoubleToInt64Bits(value);
        var biasedExponent = (int)((bits >> DoubleFractionBits) & 0x7FF);
        var fraction = (ulong)bits & ((1UL << DoubleFractionBits) - 1);
        if (biasedExponent == 0)
            return (bits < 0, 0, 0);

        var mantissa = (fraction | (1UL << DoubleFractionBits)) >> UnusedFractionBits;
        return (bits < 0, mantissa, biasedExponent - DoubleExponentBias + UnusedFractionBits);
    }

    /// <summary><c>mantissa * 10^6 / 2^shift</c> rounded half to even.</summary>
    private static ulong RoundedMicros(ulong mantissa, int shift)
    {
        if (shift >= SmallestZeroShift)
            return 0;

        var scaled = mantissa * Scale;
        var quotient = scaled >> shift;
        var remainder = scaled & ((1UL << shift) - 1);
        var half = 1UL << (shift - 1);
        return remainder > half || (remainder == half && (quotient & 1) == 1) ? quotient + 1 : quotient;
    }

    private static void AppendInteger(StringBuilder text, ulong mantissa, int exponent)
    {
        if (exponent <= LargestExactShift)
            InvariantDigits.Append(text, mantissa << exponent, minimumDigits: 1);
        else
            text.Append((new BigInteger(mantissa) << exponent).ToString(CultureInfo.InvariantCulture));
    }
}
