using System.Text;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Appends integers as invariant decimal digits, with a hyphen-minus for a negative value, without allocating.
/// </summary>
internal static class InvariantDigits
{
    private const int MaxDigits = 20;

    internal static void Append(StringBuilder text, int value)
    {
        if (value < 0)
        {
            text.Append('-');
            Append(text, (ulong)-(long)value, minimumDigits: 1);
        }
        else
        {
            Append(text, (ulong)value, minimumDigits: 1);
        }
    }

    /// <summary>
    /// Appends <paramref name="value"/> with leading zeros up to <paramref name="minimumDigits"/> digits, at most 20.
    /// </summary>
    internal static void Append(StringBuilder text, ulong value, int minimumDigits)
    {
        Span<char> digits = stackalloc char[MaxDigits];
        var start = digits.Length;
        do
        {
            digits[--start] = (char)('0' + (int)(value % 10));
            value /= 10;
        }
        while (value != 0);

        while (digits.Length - start < minimumDigits)
            digits[--start] = '0';

        for (var i = start; i < digits.Length; i++)
            text.Append(digits[i]);
    }
}
