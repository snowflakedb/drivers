using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TEXT column.
/// </summary>
/// <remarks>
/// Default mode parses numbers with the invariant culture. An integer getter returns a value only when the
/// text is an integral number inside that type's range, including a decimal point or an exponent that still
/// names an integer. <see cref="decimal"/> accepts whitespace, a leading sign, and an exponent, and rounds
/// half to even. A finite value outside the <see cref="float"/> range is a conversion error; NaN and
/// infinities pass through. Negative zero text reads as negative zero on every target framework, although
/// .NET Framework parses it as positive zero. <see cref="bool"/> accepts <c>true</c>, <c>t</c>, <c>yes</c>, <c>y</c>, <c>on</c>,
/// and <c>1</c>, or <c>false</c>, <c>f</c>, <c>no</c>, <c>n</c>, <c>off</c>, and <c>0</c>, trimmed, in any case.
/// <see cref="char"/> accepts text of one UTF-16 unit. <see cref="DateTime"/> accepts a calendar date
/// <c>yyyy-MM-dd</c>, or that date, a <c>T</c> or a space, and <c>HH:mm:ss</c> with up to nine fractional digits
/// and an optional <c>Z</c> or <c>±HH:mm</c>. An offset is converted to UTC. <see cref="TimeSpan"/> accepts
/// <c>HH:mm:ss</c> with the hour in 0–23 and the same fraction. Any other text, including empty text, is a
/// conversion error. Old-conversions mode returns the previous driver's value for the result shape when that
/// driver returned one, and the default result otherwise.
/// </remarks>
internal sealed class TextColumnConverter :
    ColumnConverter,
    IValueReader<string>,
    IValueReader<char>,
    IValueReader<bool>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<Guid>,
    IValueReader<DateTime>,
    IValueReader<TimeSpan>
{
    private const NumberStyles ThousandsFloat = NumberStyles.Float | NumberStyles.AllowThousands;

    private StringArray? _strings;

    internal TextColumnConverter(ConversionOptions options)
        : this(SFDataType.TEXT, options)
    {
    }

    /// <param name="type">
    /// The Snowflake type conversion errors name. A converter that reads another type's text with the TEXT rules
    /// passes that type.
    /// </param>
    /// <param name="options">Whether the result reads with the default conversions or the previous driver's.</param>
    internal TextColumnConverter(SFDataType type, ConversionOptions options)
        : base(type.ToString(), options)
    {
    }

    private enum FastParse
    {
        Ok,
        Format,
        Overflow,
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TEXT, scale: 0);

    /// <summary>The text at <paramref name="row"/>, or null when the value is NULL.</summary>
    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row) => TextAsChar(row);

    bool IValueReader<bool>.Read(int row)
    {
        var text = ReadText(row, typeof(bool));
        if (IsOldJson && text.Length > 0)
            return text[0] is '1' or 't' or 'T';

        return BooleanToken(text);
    }

    long IValueReader<long>.Read(int row)
    {
        var text = ReadText(row, typeof(long));
        if (IsOldJson && TryFastInt64(text, out var fast) == FastParse.Ok)
            return fast;

        if (IsOldArrow && long.TryParse(text, NumberStyles.Integer, CultureInfo.CurrentCulture, out var local))
            return local;

        return ExactInteger(text, typeof(long));
    }

    int IValueReader<int>.Read(int row)
    {
        var text = ReadText(row, typeof(int));
        if (IsOldJson && TryFastInt64(text, out var fast) == FastParse.Ok && fast is >= int.MinValue and <= int.MaxValue)
            return (int)fast;

        if (IsOldArrow && int.TryParse(text, NumberStyles.Integer, CultureInfo.CurrentCulture, out var local))
            return local;

        return NarrowInt32(ExactInteger(text, typeof(int)));
    }

    short IValueReader<short>.Read(int row)
    {
        var text = ReadText(row, typeof(short));
        if (IsOldJson && TryFastInt64(text, out var fast) == FastParse.Ok && fast is >= short.MinValue and <= short.MaxValue)
            return (short)fast;

        if (IsOldArrow && short.TryParse(text, NumberStyles.Integer, CultureInfo.CurrentCulture, out var local))
            return local;

        return NarrowInt16(ExactInteger(text, typeof(short)));
    }

    byte IValueReader<byte>.Read(int row)
    {
        var text = ReadText(row, typeof(byte));
        if (IsOldJson && TryFastInt64(text, out var fast) == FastParse.Ok && fast is >= byte.MinValue and <= byte.MaxValue)
            return (byte)fast;

        return NarrowByte(ExactInteger(text, typeof(byte)));
    }

    decimal IValueReader<decimal>.Read(int row)
    {
        var text = ReadText(row, typeof(decimal));
        if (IsOldJson && TryFastDecimal(text, out var fast))
            return fast;

        if (IsOldArrow && decimal.TryParse(text, NumberStyles.Number, CultureInfo.CurrentCulture, out var local))
            return local;

        return ParseDecimal(text);
    }

    double IValueReader<double>.Read(int row)
    {
        var text = ReadText(row, typeof(double));
        if (IsOldArrow && double.TryParse(text, ThousandsFloat, CultureInfo.CurrentCulture, out var local))
            return local;

        var styles = IsOld ? ThousandsFloat : NumberStyles.Float;
        if (!double.TryParse(text, styles, CultureInfo.InvariantCulture, out var value))
            throw ConversionFailed(typeof(double));

        return IsOld ? value : KeepNegativeZero(value, text);
    }

    float IValueReader<float>.Read(int row)
    {
        var text = ReadText(row, typeof(float));
        if (IsOldArrow && float.TryParse(text, ThousandsFloat, CultureInfo.CurrentCulture, out var local))
            return local;

        if (IsOldJson && float.TryParse(text, ThousandsFloat, CultureInfo.InvariantCulture, out var invariant))
            return invariant;

        var value = TextAsSingle(row);
        return IsOld ? value : KeepNegativeZero(value, text);
    }

    Guid IValueReader<Guid>.Read(int row) => TextAsGuid(row);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        var text = ReadText(row, typeof(DateTime));
        if (IsOldArrow && DateTime.TryParse(text, CultureInfo.CurrentCulture, DateTimeStyles.None, out var local))
            return local;

        return ParseIso(text);
    }

    TimeSpan IValueReader<TimeSpan>.Read(int row) => ParseTime(ReadText(row, typeof(TimeSpan)));

    protected override string? Text(int row) => _strings!.GetString(row);

    protected override void OnUnbind() => _strings = null;

    protected override void OnBind(IArrowArray array) =>
        _strings = array as StringArray ?? throw UnexpectedArrowType(array);

    protected override object GetNonNullValue(int row) => ReadText(row, typeof(string));

    private bool BooleanToken(string text)
    {
        var token = text.Trim();
        if (IsTrueToken(token))
            return true;

        if (IsFalseToken(token))
            return false;

        throw ConversionFailed(typeof(bool));
    }

    private long ExactInteger(string text, Type target)
    {
        try
        {
            var value = decimal.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
            if (value != decimal.Truncate(value) || HasDroppedFraction(text))
                throw ConversionFailed(target);

            return (long)value;
        }
        catch (FormatException ex)
        {
            throw ConversionFailed(target, ex);
        }
        catch (OverflowException ex)
        {
            throw ConversionFailed(target, ex);
        }
    }

    private static bool HasDroppedFraction(string text)
    {
        var mantissaEnd = text.IndexOfAny(new[] { 'e', 'E' });
        var exponent = 0L;
        if (mantissaEnd < 0)
            mantissaEnd = text.Length;
        else if (!long.TryParse(text.Substring(mantissaEnd + 1), NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out exponent))
            return true;

        var digits = new StringBuilder();
        var integerDigits = -1;
        for (var i = 0; i < mantissaEnd; i++)
        {
            if (text[i] == '.')
                integerDigits = digits.Length;
            else if (text[i] is >= '0' and <= '9')
                digits.Append(text[i]);
        }

        if (integerDigits < 0)
            integerDigits = digits.Length;

        var pointPosition = integerDigits + exponent;
        if (pointPosition >= digits.Length)
            return false;

        for (var i = (int)Math.Max(pointPosition, 0); i < digits.Length; i++)
        {
            if (digits[i] != '0')
                return true;
        }

        return false;
    }

    private int NarrowInt32(long value) =>
        value is >= int.MinValue and <= int.MaxValue
            ? (int)value
            : throw ConversionFailed(typeof(int));

    private short NarrowInt16(long value) =>
        value is >= short.MinValue and <= short.MaxValue
            ? (short)value
            : throw ConversionFailed(typeof(short));

    private byte NarrowByte(long value) =>
        value is >= byte.MinValue and <= byte.MaxValue
            ? (byte)value
            : throw ConversionFailed(typeof(byte));

    private decimal ParseDecimal(string text)
    {
        try
        {
            return decimal.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
        }
        catch (FormatException ex)
        {
            throw ConversionFailed(typeof(decimal), ex);
        }
        catch (OverflowException ex)
        {
            throw ConversionFailed(typeof(decimal), ex);
        }
    }

    private DateTime ParseIso(string text)
    {
        text = text.Trim();
        if (!TryDate(text, out var year, out var month, out var day, out var index))
            throw NotADate();

        if (index == text.Length)
            return BuildDate(year, month, day, 0, 0, 0, 0, null);

        if (text[index] is not (' ' or 'T'))
            throw NotADate();

        index++;
        if (!TryClock(text, ref index, out var hour, out var minute, out var second))
            throw NotADate();

        var ticks = 0;
        if (index < text.Length && text[index] == '.' && !TryFraction(text, ref index, out ticks))
            throw NotADate();

        if (!TryZone(text, index, out var offset))
            throw NotADate();

        return BuildDate(year, month, day, hour, minute, second, ticks, offset);
    }

    private TimeSpan ParseTime(string text)
    {
        text = text.Trim();
        var index = 0;
        if (!TryClock(text, ref index, out var hour, out var minute, out var second))
            throw NotATime();

        var ticks = 0;
        if (index < text.Length && (!TryFraction(text, ref index, out ticks) || index != text.Length))
            throw NotATime();

        return new TimeSpan(hour, minute, second).Add(TimeSpan.FromTicks(ticks));
    }

    private DateTime BuildDate(int year, int month, int day, int hour, int minute, int second, int ticks, TimeSpan? offset)
    {
        try
        {
            var local = new DateTime(year, month, day, hour, minute, second, DateTimeKind.Unspecified).AddTicks(ticks);
            return offset is null ? local : new DateTimeOffset(local, offset.Value).UtcDateTime;
        }
        catch (ArgumentOutOfRangeException ex)
        {
            throw ConversionFailed(typeof(DateTime), ex);
        }
    }

    private Exception NotADate() => ConversionFailed(typeof(DateTime));

    private Exception NotATime() => ConversionFailed(typeof(TimeSpan));

    private static double KeepNegativeZero(double value, string text) =>
        value == 0 && IsNegativeText(text) ? -0.0d : value;

    private static float KeepNegativeZero(float value, string text) =>
        value == 0 && IsNegativeText(text) ? -0.0f : value;

    private static bool IsNegativeText(string text) => text.TrimStart().StartsWith("-", StringComparison.Ordinal);

    private static bool IsTrueToken(string token) =>
        token.Equals("true", StringComparison.OrdinalIgnoreCase)
        || token.Equals("t", StringComparison.OrdinalIgnoreCase)
        || token.Equals("yes", StringComparison.OrdinalIgnoreCase)
        || token.Equals("y", StringComparison.OrdinalIgnoreCase)
        || token.Equals("on", StringComparison.OrdinalIgnoreCase)
        || token.Equals("1", StringComparison.OrdinalIgnoreCase);

    private static bool IsFalseToken(string token) =>
        token.Equals("false", StringComparison.OrdinalIgnoreCase)
        || token.Equals("f", StringComparison.OrdinalIgnoreCase)
        || token.Equals("no", StringComparison.OrdinalIgnoreCase)
        || token.Equals("n", StringComparison.OrdinalIgnoreCase)
        || token.Equals("off", StringComparison.OrdinalIgnoreCase)
        || token.Equals("0", StringComparison.OrdinalIgnoreCase);

    /// <summary>Optional leading minus, then digits. Empty text is 0.</summary>
    private static FastParse TryFastInt64(string text, out long result)
    {
        result = 0;
        var index = 0;
        var negative = false;
        if (text.Length > 0 && text[0] == '-')
        {
            negative = true;
            index++;
        }

        for (; index < text.Length; index++)
        {
            if ((ulong)result > 0x7fffffffffffffffUL / 10)
                return FastParse.Overflow;

            var digit = text[index] - '0';
            if ((uint)digit > 9)
                return FastParse.Format;

            unchecked
            {
                result = (result * 10) + digit;
            }
        }

        if (negative)
        {
            unchecked
            {
                result = -result;
            }

            if (result > 0)
                return FastParse.Overflow;
        }
        else if (result < 0)
        {
            return FastParse.Overflow;
        }

        return FastParse.Ok;
    }

    /// <summary>Optional leading minus, digits, and one decimal point. Empty text is 0. No plus, whitespace, or exponent.</summary>
    private static bool TryFastDecimal(string text, out decimal result)
    {
        result = 0;
        var dot = text.IndexOf('.');
        if (dot < 0)
        {
            if (text.Length > 19)
                return decimal.TryParse(text, NumberStyles.Number, CultureInfo.InvariantCulture, out result);

            var status = TryFastInt64(text, out var exact);
            if (status == FastParse.Ok)
            {
                result = exact;
                return true;
            }

            return status == FastParse.Overflow
                && decimal.TryParse(text, NumberStyles.Number, CultureInfo.InvariantCulture, out result);
        }

        if (dot + 1 < text.Length && text[dot + 1] == '-')
            return false;

        var intStatus = TryFastInt64(text.Substring(0, dot), out var intPart);
        if (intStatus == FastParse.Format)
            return false;

        long fraction = 0;
        var fractionStatus = intStatus == FastParse.Ok
            ? TryFastInt64(text.Substring(dot + 1), out fraction)
            : FastParse.Overflow;
        if (fractionStatus == FastParse.Format)
            return false;

        if (intStatus == FastParse.Overflow || fractionStatus == FastParse.Overflow)
            return decimal.TryParse(text, NumberStyles.Number, CultureInfo.InvariantCulture, out result);

        if (fraction < 0)
            return false;

        var negative = false;
        if (intPart < 0)
        {
            negative = true;
            unchecked
            {
                intPart = -intPart;
            }

            if (intPart < 0)
                return false;
        }
        else if (intPart == 0 && text.Length > 0 && text[0] == '-')
        {
            negative = true;
        }

        var scale = text.Length - dot - 1;
        if (scale > 28)
            return decimal.TryParse(text, NumberStyles.Number, CultureInfo.InvariantCulture, out result);

        var whole = new decimal(intPart);
        var part = new decimal((int)(fraction & 0xffffffff), (int)((fraction >> 32) & 0xffffffff), 0, false, (byte)scale);
        var sum = whole + part;
        result = negative ? -sum : sum;
        return true;
    }

    private static bool TryDate(string text, out int year, out int month, out int day, out int index)
    {
        year = 0;
        month = 0;
        day = 0;
        index = 0;
        if (text.Length < 10 || text[4] != '-' || text[7] != '-')
            return false;

        if (!TryDigits(text, 0, 4, out year) || !TryDigits(text, 5, 2, out month) || !TryDigits(text, 8, 2, out day))
            return false;

        if (month is < 1 or > 12 || day is < 1 or > 31)
            return false;

        index = 10;
        return true;
    }

    private static bool TryClock(string text, ref int index, out int hour, out int minute, out int second)
    {
        hour = 0;
        minute = 0;
        second = 0;
        if (index + 8 > text.Length || text[index + 2] != ':' || text[index + 5] != ':')
            return false;

        if (!TryDigits(text, index, 2, out hour)
            || !TryDigits(text, index + 3, 2, out minute)
            || !TryDigits(text, index + 6, 2, out second))
            return false;

        if (hour > 23 || minute > 59 || second > 59)
            return false;

        index += 8;
        return true;
    }

    private static bool TryFraction(string text, ref int index, out int ticks)
    {
        ticks = 0;
        if (index >= text.Length || text[index] != '.')
            return false;

        var start = index + 1;
        var end = start;
        while (end < text.Length && (uint)(text[end] - '0') <= 9)
            end++;

        var count = end - start;
        if (count is < 1 or > 9)
            return false;

        var digits = text.Substring(start, Math.Min(count, 7)).PadRight(7, '0');
        ticks = int.Parse(digits, NumberStyles.None, CultureInfo.InvariantCulture);
        index = end;
        return true;
    }

    private static bool TryZone(string text, int index, out TimeSpan? offset)
    {
        offset = null;
        if (index == text.Length)
            return true;

        if (text[index] == 'Z' && index == text.Length - 1)
        {
            offset = TimeSpan.Zero;
            return true;
        }

        if (text[index] is not ('+' or '-') || text.Length - index != 6 || text[index + 3] != ':')
            return false;

        if (!TryDigits(text, index + 1, 2, out var hour) || !TryDigits(text, index + 4, 2, out var minute))
            return false;

        if (hour > 23 || minute > 59)
            return false;

        var span = new TimeSpan(hour, minute, 0);
        offset = text[index] == '-' ? -span : span;
        return true;
    }

    private static bool TryDigits(string text, int index, int count, out int value)
    {
        value = 0;
        if ((uint)index > (uint)text.Length || count < 0 || index > text.Length - count)
            return false;

        for (var i = 0; i < count; i++)
        {
            var digit = text[index + i] - '0';
            if ((uint)digit > 9)
                return false;

            value = (value * 10) + digit;
        }

        return true;
    }
}
