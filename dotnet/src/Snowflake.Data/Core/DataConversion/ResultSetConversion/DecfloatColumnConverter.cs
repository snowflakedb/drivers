using System.Globalization;
using System.Numerics;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a DECFLOAT column.
/// </summary>
/// <remarks>
/// The column arrives as an Arrow struct of an <c>exponent</c> (<see cref="short"/>) and a
/// <c>significand</c> (big-endian two's-complement bytes). The value is
/// <c>significand × 10^exponent</c>. <see cref="ColumnConverter.GetValue"/> is that value as text:
/// plain digits while the plain form has at most 38 digits, and normalized scientific notation
/// otherwise. Default mode and an old Arrow result use an upper-case <c>E</c>. An old JSON
/// result uses a lower-case <c>e</c>. Trailing zeros in the significand stay in the text.
/// Default mode reads an integer only when the value is integral and inside the target range,
/// reads <see cref="decimal"/> as the nearest value of scale at most 28, reads <see cref="double"/>
/// as the nearest value or an infinity outside its range on every target framework, and reads
/// <see cref="float"/> only when that value is finite. A NULL value read as <see cref="string"/>
/// is null. Every other reader rejects NULL before it converts the value. Old-conversions mode returns the
/// previous driver's parse of the text for the result shape when that parse succeeded, and the default
/// result otherwise.
/// </remarks>
internal sealed class DecfloatColumnConverter :
    ColumnConverter,
    IValueReader<string>,
    IValueReader<char>,
    IValueReader<bool>,
    IValueReader<byte>,
    IValueReader<short>,
    IValueReader<int>,
    IValueReader<long>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<DateTime>,
    IValueReader<Guid>
{
    private const int MaxPlainFormatDigits = 38;
    private const int MaxSignificandBytes = 16;
    private const int MaxDecimalScale = 28;

    private static readonly BigInteger MaxDecimalCoefficient =
        BigInteger.Parse("79228162514264337593543950335", CultureInfo.InvariantCulture);

    private Int16Array? _exponents;
    private BinaryArray? _significands;

    internal DecfloatColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.DECFLOAT), options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.DECFLOAT, scale: 0);

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row)
    {
        if (!IsOld)
        {
            ThrowIfNull(row, typeof(char));
            throw ConversionFailed(typeof(char));
        }

        var text = ReadText(row, typeof(char));
        return text.Length == 0 ? throw ConversionFailed(typeof(char)) : text[0];
    }

    bool IValueReader<bool>.Read(int row)
    {
        ThrowIfNull(row, typeof(bool));
        if (!IsOldJson)
            return !Pair(row).Significand.IsZero;

        var text = Text(row);
        return text.Length == 0 ? throw ConversionFailed(typeof(bool)) : text[0] is '1' or 't' or 'T';
    }

    byte IValueReader<byte>.Read(int row)
    {
        ThrowIfNull(row, typeof(byte));
        if (IsOldJson && TryJsonNarrow(row, byte.MinValue, byte.MaxValue, static value => (byte)value, out var narrowed))
            return narrowed;

        return ExactInteger(row, byte.MinValue, byte.MaxValue, static value => (byte)value);
    }

    short IValueReader<short>.Read(int row)
    {
        ThrowIfNull(row, typeof(short));
        if (IsOldArrow && TryArrowNumber(row, static text => Convert.ToInt16(text), out var converted))
            return converted;

        if (IsOldJson && TryJsonNarrow(row, short.MinValue, short.MaxValue, static value => (short)value, out var narrowed))
            return narrowed;

        return ExactInteger(row, short.MinValue, short.MaxValue, static value => (short)value);
    }

    int IValueReader<int>.Read(int row)
    {
        ThrowIfNull(row, typeof(int));
        if (IsOldArrow && TryArrowNumber(row, static text => Convert.ToInt32(text), out var converted))
            return converted;

        if (IsOldJson && TryJsonNarrow(row, int.MinValue, int.MaxValue, static value => (int)value, out var narrowed))
            return narrowed;

        return ExactInteger(row, int.MinValue, int.MaxValue, static value => (int)value);
    }

    long IValueReader<long>.Read(int row)
    {
        ThrowIfNull(row, typeof(long));
        if (IsOldArrow && TryArrowNumber(row, static text => Convert.ToInt64(text), out var converted))
            return converted;

        if (IsOldJson && TryFastParseInt64(Text(row), out var parsed))
            return parsed;

        return ExactInteger(row, long.MinValue, long.MaxValue, static value => value);
    }

    decimal IValueReader<decimal>.Read(int row)
    {
        ThrowIfNull(row, typeof(decimal));
        if (IsOldArrow && TryArrowNumber(row, static text => Convert.ToDecimal(text), out var converted))
            return converted;

        if (IsOldJson && decimal.TryParse(Text(row), NumberStyles.Number, CultureInfo.InvariantCulture, out var parsed))
            return parsed;

        var (significand, exponent) = Pair(row);
        return TryDecimal(significand, exponent, out var value)
            ? value
            : throw ConversionFailed(typeof(decimal));
    }

    double IValueReader<double>.Read(int row)
    {
        var text = ReadText(row, typeof(double));
        if (IsOldArrow && double.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.CurrentCulture, out var local))
            return local;

        if (double.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.InvariantCulture, out var value))
            return value;

        // .NET Framework rejects text outside the double range, which .NET Core reads as an infinity.
        return Pair(row).Significand.Sign < 0 ? double.NegativeInfinity : double.PositiveInfinity;
    }

    float IValueReader<float>.Read(int row)
    {
        var text = ReadText(row, typeof(float));
        if (IsOldArrow && float.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.CurrentCulture, out var local))
            return local;

        if (IsOldJson && float.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.InvariantCulture, out var parsed))
            return parsed;

        return FiniteFloat(text);
    }

    DateTime IValueReader<DateTime>.Read(int row)
    {
        var text = ReadText(row, typeof(DateTime));
        if (IsOldArrow && DateTime.TryParse(text, CultureInfo.InvariantCulture, DateTimeStyles.None, out var value))
            return value;

        throw ConversionFailed(typeof(DateTime));
    }

    Guid IValueReader<Guid>.Read(int row) => TextAsGuid(row);

    protected override void OnUnbind()
    {
        _exponents = null;
        _significands = null;
    }

    protected override void OnBind(IArrowArray array)
    {
        if (array is not StructArray structs || array.Data.DataType is not StructType type)
            throw UnexpectedArrowType(array);

        var exponentIndex = type.GetFieldIndex("exponent", StringComparer.Ordinal);
        var significandIndex = type.GetFieldIndex("significand", StringComparer.Ordinal);
        if (exponentIndex < 0 || significandIndex < 0
            || structs.Fields[exponentIndex] is not Int16Array exponents
            || structs.Fields[significandIndex] is not BinaryArray significands)
            throw UnexpectedArrowType(array);

        _exponents = exponents;
        _significands = significands;
    }

    protected override object GetNonNullValue(int row) => Text(row);

    protected override string Text(int row)
    {
        var (significand, exponent) = Pair(row);
        var text = Format(significand, exponent);
        return IsOldJson ? text.Replace('E', 'e') : text;
    }

    private (BigInteger Significand, short Exponent) Pair(int row)
    {
        if (_exponents is null || _significands is null)
            throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "A DECFLOAT column is read with no batch bound.");

        if (_exponents.GetValue(row) is not short exponent)
            throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "A DECFLOAT exponent is null.");

        if (_significands.IsNull(row))
            return (BigInteger.Zero, exponent);

        return (Significand(_significands.GetBytes(row)), exponent);
    }

    private static BigInteger Significand(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length > MaxSignificandBytes)
            throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, $"A DECFLOAT significand is {bytes.Length} bytes.");

        return BigIntegerHelper.FromBigEndianSigned(bytes);
    }

    private static string Format(BigInteger significand, short exponent)
    {
        if (significand.IsZero)
            return "0";

        var negative = significand.Sign < 0;
        var digits = BigInteger.Abs(significand).ToString(CultureInfo.InvariantCulture);
        var sign = negative ? "-" : "";
        var plainDigits = PlainDigitCount(digits.Length, exponent);
        if (plainDigits > MaxPlainFormatDigits)
        {
            var adjusted = exponent + digits.Length - 1;
            var coefficient = digits.Length == 1
                ? digits
                : digits.Substring(0, 1) + "." + digits.Substring(1);
            return sign + coefficient + "E" + adjusted.ToString(CultureInfo.InvariantCulture);
        }

        if (exponent >= 0)
            return sign + digits + new string('0', exponent);

        var scale = -exponent;
        if (scale >= digits.Length)
            return sign + "0." + new string('0', scale - digits.Length) + digits;

        var point = digits.Length - scale;
        return sign + digits.Substring(0, point) + "." + digits.Substring(point);
    }

    private static int PlainDigitCount(int digitCount, short exponent)
    {
        if (exponent >= 0)
            return digitCount + exponent;

        var scale = -exponent;
        return scale < digitCount ? digitCount : scale;
    }

    private T ExactInteger<T>(int row, long min, long max, Func<long, T> cast)
    {
        if (!TryExactInteger(row, out var integer))
            throw ConversionFailed(typeof(T));

        if (integer < min || integer > max)
            throw ConversionFailed(typeof(T));

        return cast((long)integer);
    }

    private bool TryExactInteger(int row, out BigInteger integer)
    {
        var (significand, exponent) = Pair(row);
        if (exponent >= 0)
        {
            integer = exponent == 0 ? significand : significand * BigInteger.Pow(10, exponent);
            return true;
        }

        var factor = BigInteger.Pow(10, -exponent);
        if (significand % factor != 0)
        {
            integer = BigInteger.Zero;
            return false;
        }

        integer = significand / factor;
        return true;
    }

    private bool TryJsonNarrow<T>(int row, long min, long max, Func<long, T> cast, out T value)
        where T : struct
    {
        if (TryFastParseInt64(Text(row), out var wide) && wide >= min && wide <= max)
        {
            value = cast(wide);
            return true;
        }

        value = default;
        return false;
    }

    private bool TryArrowNumber<T>(int row, Func<string, T> convert, out T value)
        where T : struct
    {
        try
        {
            value = convert(Text(row));
            return true;
        }
        catch (Exception cause) when (cause is FormatException or OverflowException)
        {
            value = default;
            return false;
        }
    }

    private float FiniteFloat(string text)
    {
        var parsed = float.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var value);
        if (!parsed || float.IsInfinity(value) || float.IsNaN(value))
            throw ConversionFailed(typeof(float));

        return value;
    }

    private static bool TryFastParseInt64(string text, out long result)
    {
        result = 0;
        var i = 0;
        var negative = false;
        if (text.Length > 0 && text[0] == '-')
        {
            negative = true;
            i++;
        }

        for (; i < text.Length; i++)
        {
            if ((ulong)result > 0x7fffffffffffffff / 10 || (uint)(text[i] - '0') > 9)
                return false;

            result = unchecked((result * 10) + (text[i] - '0'));
        }

        if (negative)
        {
            result = unchecked(-result);
            return result <= 0;
        }

        return result >= 0;
    }

    private static bool TryDecimal(BigInteger significand, int exponent, out decimal result)
    {
        result = 0m;
        if (significand.IsZero)
            return true;

        var negative = significand.Sign < 0;
        var coefficient = BigInteger.Abs(significand);
        var scale = 0;
        if (exponent > 0)
            coefficient *= BigInteger.Pow(10, exponent);
        else if (exponent < 0)
            scale = -exponent;

        StripTrailingZeros(ref coefficient, ref scale);
        for (var dropped = Math.Max(0, scale - MaxDecimalScale); dropped <= scale; dropped++)
        {
            var rounded = DivideHalfToEven(coefficient, dropped);
            if (rounded > MaxDecimalCoefficient)
                continue;

            if (rounded.IsZero)
                return true;

            var roundedScale = scale - dropped;
            StripTrailingZeros(ref rounded, ref roundedScale);
            result = ToDecimal(rounded, roundedScale, negative);
            return true;
        }

        return false;
    }

    private static void StripTrailingZeros(ref BigInteger coefficient, ref int scale)
    {
        while (scale > 0 && coefficient % 10 == 0)
        {
            coefficient /= 10;
            scale--;
        }
    }

    private static BigInteger DivideHalfToEven(BigInteger value, int digits)
    {
        if (digits == 0)
            return value;

        var divisor = BigInteger.Pow(10, digits);
        var quotient = BigInteger.DivRem(value, divisor, out var remainder);
        var twice = remainder * 2;
        if (twice > divisor || (twice == divisor && !quotient.IsEven))
            quotient += 1;

        return quotient;
    }

    private static decimal ToDecimal(BigInteger coefficient, int scale, bool negative)
    {
        var bytes = coefficient.ToByteArray();
        return new decimal(Word(bytes, 0), Word(bytes, 4), Word(bytes, 8), negative, (byte)scale);
    }

    private static int Word(byte[] bytes, int offset)
    {
        var word = 0;
        for (var i = 0; i < 4; i++)
        {
            var index = offset + i;
            if (index < bytes.Length)
                word |= bytes[index] << (8 * i);
        }

        return word;
    }
}
