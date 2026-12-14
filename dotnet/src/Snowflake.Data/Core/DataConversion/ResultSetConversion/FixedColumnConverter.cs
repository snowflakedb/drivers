using System.Buffers.Binary;
using System.Globalization;
using System.Numerics;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a FIXED column. Scale 0 is an integer NUMBER. A positive scale is a decimal NUMBER.
/// </summary>
/// <remarks>
/// The server picks the narrowest Arrow type for each batch, so one column arrives as Int8, Int16, Int32,
/// Int64, or Decimal128. The array holds the unscaled coefficient and the constructor holds the column
/// scale. Default mode and old JSON format that coefficient with the column scale. Old Arrow formats
/// the value the previous driver built: an integer batch divided by 10^scale, which drops trailing zeros,
/// or <see cref="Decimal128Array.GetValue"/> for a decimal batch.
/// Default mode returns a <see cref="long"/> when the coefficient fits, and a <see cref="decimal"/> otherwise.
/// A scale above 28 rounds that decimal half to even onto 28 places. Old JSON parses the full text for a scale
/// above 28 whose parts do not fit in <see cref="long"/>. Integer getters in default mode return the quotient only
/// when it is exact; old Arrow truncates toward zero. A coefficient outside <see cref="decimal"/> is still text.
/// <see cref="double"/> and <see cref="float"/> read that text, except old Arrow, which casts the value it built.
/// Where the previous driver could not build a value, the old modes return the default result.
/// </remarks>
internal sealed class FixedColumnConverter :
    ColumnConverter,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<string>,
    IValueReader<bool>,
    IValueReader<char>
{
    private const int Decimal128Width = 16;
    private const int DecimalScaleLimit = 28;

    private static readonly decimal[] DecimalPowers = CreateDecimalPowers();
    private static readonly long[] LongPowers = CreateLongPowers();

    private readonly long _scale;
    private readonly BigInteger _scaleDivisor;

    private PhysicalType _physicalType;
    private Int8Array? _int8;
    private Int16Array? _int16;
    private Int32Array? _int32;
    private Int64Array? _int64;
    private Decimal128Array? _decimal128;

    internal FixedColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.FIXED), options)
    {
        if (scale is < 0 or > 38)
            throw new ArgumentOutOfRangeException(nameof(scale));

        _scale = scale;
        _scaleDivisor = scale == 0 ? BigInteger.One : BigInteger.Pow(10, (int)scale);
    }

    private enum PhysicalType
    {
        Int8,
        Int16,
        Int32,
        Int64,
        Decimal128,
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.FIXED, _scale);

    private Int8Array Int8 => _int8 ?? throw Unbound(PhysicalType.Int8);

    private Int16Array Int16 => _int16 ?? throw Unbound(PhysicalType.Int16);

    private Int32Array Int32 => _int32 ?? throw Unbound(PhysicalType.Int32);

    private Int64Array Int64 => _int64 ?? throw Unbound(PhysicalType.Int64);

    private Decimal128Array Decimal128 => _decimal128 ?? throw Unbound(PhysicalType.Decimal128);

    private bool IsIntegerBatch => _physicalType != PhysicalType.Decimal128;

    long IValueReader<long>.Read(int row) => ReadInteger(row, typeof(long));

    int IValueReader<int>.Read(int row) =>
        (int)Narrow(ReadInteger(row, typeof(int)), int.MinValue, int.MaxValue, typeof(int));

    short IValueReader<short>.Read(int row) =>
        (short)Narrow(ReadInteger(row, typeof(short)), short.MinValue, short.MaxValue, typeof(short));

    byte IValueReader<byte>.Read(int row) =>
        (byte)Narrow(ReadInteger(row, typeof(byte)), byte.MinValue, byte.MaxValue, typeof(byte));

    decimal IValueReader<decimal>.Read(int row)
    {
        ThrowIfNull(row, typeof(decimal));
        return Mode switch
        {
            ConversionMode.OldJson => OldJsonDecimal(row),
            ConversionMode.OldArrow when TryOldArrowDecimal(row, out var built) => built,
            _ => DefaultDecimal(row, typeof(decimal)),
        };
    }

    double IValueReader<double>.Read(int row)
    {
        ThrowIfNull(row, typeof(double));
        if (IsOldArrow && !(_scale == 0 && IsIntegerBatch) && TryOldArrowDecimal(row, out var built))
            return (double)built;

        if (_scale == 0 && TryReadIntegral(row, out var integral))
            return integral;

        return TextAsDouble(row);
    }

    float IValueReader<float>.Read(int row)
    {
        ThrowIfNull(row, typeof(float));
        if (IsOldArrow && !(_scale == 0 && IsIntegerBatch) && TryOldArrowDecimal(row, out var built))
            return (float)built;

        if (_scale == 0 && TryReadIntegral(row, out var integral))
            return integral;

        return TextAsSingle(row);
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    bool IValueReader<bool>.Read(int row)
    {
        ThrowIfNull(row, typeof(bool));
        if (IsOldJson)
            return Format(ReadUnscaled(row))[0] is '1' or 't' or 'T';

        return !ReadUnscaled(row).IsZero;
    }

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        return IsOldJson ? Format(ReadUnscaled(row))[0] : throw ConversionFailed(typeof(char));
    }

    protected override string? Text(int row)
    {
        if (IsNull(row))
            return null;

        if (IsOldArrow && TryOldArrowDecimal(row, out var built))
            return built.ToString(CultureInfo.CurrentCulture);

        return Format(ReadUnscaled(row));
    }

    protected override void OnUnbind()
    {
        _int8 = null;
        _int16 = null;
        _int32 = null;
        _int64 = null;
        _decimal128 = null;
    }

    protected override void OnBind(IArrowArray array)
    {
        switch (array)
        {
            case Int8Array int8:
                _int8 = int8;
                _physicalType = PhysicalType.Int8;
                break;
            case Int16Array int16:
                _int16 = int16;
                _physicalType = PhysicalType.Int16;
                break;
            case Int32Array int32:
                _int32 = int32;
                _physicalType = PhysicalType.Int32;
                break;
            case Int64Array int64:
                _int64 = int64;
                _physicalType = PhysicalType.Int64;
                break;
            case Decimal128Array decimal128:
                _decimal128 = decimal128;
                _physicalType = PhysicalType.Decimal128;
                break;
            default:
                throw UnexpectedArrowType(array);
        }
    }

    // TODO(SNOW-4636723) future milestone: return a value outside the decimal range as a string when ALLOW_NUMBER_OVERFLOW_AS_STRING is set.
    protected override object GetNonNullValue(int row)
    {
        switch (Mode)
        {
            case ConversionMode.OldJson when _scale > 0:
                return OldJsonDecimal(row);
            case ConversionMode.OldArrow when _scale == 0 && IsIntegerBatch && TryReadIntegral(row, out var coefficient):
                return coefficient;
            case ConversionMode.OldArrow when TryOldArrowDecimal(row, out var built):
                return built;
            default:
                if (_scale == 0 && TryReadIntegral(row, out var integral))
                    return integral;

                return DefaultDecimal(row, typeof(object));
        }
    }

    private long ReadInteger(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (_scale == 0)
            return TryReadIntegral(row, out var integral) ? integral : throw ConversionFailed(target);

        if (_scale < LongPowers.Length && TryReadIntegral(row, out var coefficient))
        {
            var divisor = LongPowers[_scale];
            if (coefficient % divisor != 0 && !(IsOldArrow && TryOldArrowDecimal(row, out _)))
                throw ConversionFailed(target);

            return coefficient / divisor;
        }

        var unscaled = ReadUnscaled(row);
        if (unscaled % _scaleDivisor != BigInteger.Zero && !(IsOldArrow && TryOldArrowDecimal(row, out _)))
            throw ConversionFailed(target);

        var quotient = unscaled / _scaleDivisor;
        if (quotient < long.MinValue || quotient > long.MaxValue)
            throw ConversionFailed(target);

        return (long)quotient;
    }

    private long Narrow(long value, long min, long max, Type target) =>
        value >= min && value <= max
            ? value
            : throw ConversionFailed(target);

    private decimal DefaultDecimal(int row, Type target) =>
        _scale <= DecimalScaleLimit && TryReadIntegral(row, out var coefficient)
            ? DecimalWithScale(coefficient, (int)_scale)
            : Scaled(ReadUnscaled(row), (int)_scale, target);

    private decimal OldJsonDecimal(int row)
    {
        if (_scale > DecimalScaleLimit)
        {
            var unscaled = ReadUnscaled(row);
            var magnitude = BigInteger.Abs(unscaled);
            var integerPart = magnitude / _scaleDivisor;
            var fraction = magnitude % _scaleDivisor;
            var partsFitLong = integerPart <= long.MaxValue && fraction <= long.MaxValue;
            if (!partsFitLong
                && decimal.TryParse(Format(unscaled), NumberStyles.Number, CultureInfo.InvariantCulture, out var parsed))
            {
                return parsed;
            }
        }

        return DefaultDecimal(row, typeof(decimal));
    }

    /// <summary>
    /// The value the previous driver's Arrow result builds for the non-NULL value at <paramref name="row"/>, or
    /// false where it cannot build one.
    /// </summary>
    private bool TryOldArrowDecimal(int row, out decimal value)
    {
        value = default;
        if (IsIntegerBatch)
        {
            if (_scale > DecimalScaleLimit || !TryReadIntegral(row, out var coefficient))
                return false;

            value = _scale == 0 ? coefficient : coefficient / DecimalPowers[_scale];
            return true;
        }

        try
        {
            if (Decimal128.GetValue(row) is not { } built)
                return false;

            value = built;
            return true;
        }
        catch (OverflowException)
        {
            return false;
        }
    }

    private decimal Scaled(BigInteger unscaled, int scale, Type target)
    {
        try
        {
            return DecimalWithScale(unscaled, scale);
        }
        catch (OverflowException ex)
        {
            throw ConversionFailed(target, ex);
        }
    }

    private bool TryReadIntegral(int row, out long value)
    {
        switch (_physicalType)
        {
            case PhysicalType.Int8:
                value = Int8.Values[row];
                return true;
            case PhysicalType.Int16:
                value = Int16.Values[row];
                return true;
            case PhysicalType.Int32:
                value = Int32.Values[row];
                return true;
            case PhysicalType.Int64:
                value = Int64.Values[row];
                return true;
            default:
                ReadInt128Words(row, out value, out var high);
                return high == value >> 63;
        }
    }

    private BigInteger ReadUnscaled(int row) => _physicalType switch
    {
        PhysicalType.Int8 => Int8.Values[row],
        PhysicalType.Int16 => Int16.Values[row],
        PhysicalType.Int32 => Int32.Values[row],
        PhysicalType.Int64 => Int64.Values[row],
        PhysicalType.Decimal128 => ReadInt128(row),
        _ => throw new InvalidOperationException($"Unexpected FIXED physical type {_physicalType}."),
    };

    private BigInteger ReadInt128(int row)
    {
        ReadInt128Words(row, out var low, out var high);
        return high == low >> 63 ? low : ((BigInteger)high << 64) + unchecked((ulong)low);
    }

    private void ReadInt128Words(int row, out long low, out long high)
    {
        var bytes = Decimal128.ValueBuffer.Span.Slice((Decimal128.Offset + row) * Decimal128Width, Decimal128Width);
        low = BinaryPrimitives.ReadInt64LittleEndian(bytes);
        high = BinaryPrimitives.ReadInt64LittleEndian(bytes.Slice(sizeof(long)));
    }

    // TODO(SNOW-4483010) future milestone: format with the culture the client configures instead of always the invariant one.
    private string Format(BigInteger unscaled)
    {
        if (_scale == 0)
            return unscaled.ToString(CultureInfo.InvariantCulture);

        var scale = (int)_scale;
        var negative = unscaled.Sign < 0;
        var digits = BigInteger.Abs(unscaled).ToString(CultureInfo.InvariantCulture);
        if (digits.Length <= scale)
            digits = digits.PadLeft(scale + 1, '0');

        var point = digits.Length - scale;
        var text = digits.Insert(point, ".");
        return negative ? string.Concat("-", text) : text;
    }

    private static decimal DecimalWithScale(long coefficient, int scale)
    {
        var negative = coefficient < 0;
        var magnitude = negative ? unchecked(0UL - (ulong)coefficient) : (ulong)coefficient;
        return new decimal(unchecked((int)magnitude), unchecked((int)(magnitude >> 32)), 0, negative, (byte)scale);
    }

    private static decimal DecimalWithScale(BigInteger unscaled, int scale)
    {
        if (scale > DecimalScaleLimit)
            return DecimalWithScale(RoundHalfToEven(unscaled, scale - DecimalScaleLimit), DecimalScaleLimit);

        if ((uint)scale > DecimalScaleLimit)
            throw new OverflowException();

        var negative = unscaled.Sign < 0;
        var magnitude = BigInteger.Abs(unscaled);
        if (magnitude > (BigInteger)decimal.MaxValue)
            throw new OverflowException();

        var bytes = magnitude.ToByteArray();
        return new decimal(Word(bytes, 0), Word(bytes, 4), Word(bytes, 8), negative, (byte)scale);
    }

    private static BigInteger RoundHalfToEven(BigInteger unscaled, int droppedDigits)
    {
        var factor = BigInteger.Pow(10, droppedDigits);
        var negative = unscaled.Sign < 0;
        var magnitude = BigInteger.Abs(unscaled);
        var quotient = BigInteger.DivRem(magnitude, factor, out var remainder);
        var twiceRemainder = remainder * 2;
        if (twiceRemainder > factor || (twiceRemainder == factor && !quotient.IsEven))
            quotient += BigInteger.One;

        return negative ? -quotient : quotient;
    }

    private static decimal[] CreateDecimalPowers()
    {
        var powers = new decimal[DecimalScaleLimit + 1];
        powers[0] = 1m;
        for (var i = 1; i <= DecimalScaleLimit; i++)
            powers[i] = powers[i - 1] * 10m;

        return powers;
    }

    private static long[] CreateLongPowers()
    {
        var powers = new long[19];
        powers[0] = 1L;
        for (var i = 1; i < powers.Length; i++)
            powers[i] = powers[i - 1] * 10L;

        return powers;
    }

    private static InvalidOperationException Unbound(PhysicalType physicalType) =>
        new($"FIXED column is not bound to {physicalType}.");

    private static int Word(byte[] bytes, int offset)
    {
        var b0 = offset < bytes.Length ? bytes[offset] : (byte)0;
        var b1 = offset + 1 < bytes.Length ? bytes[offset + 1] : (byte)0;
        var b2 = offset + 2 < bytes.Length ? bytes[offset + 2] : (byte)0;
        var b3 = offset + 3 < bytes.Length ? bytes[offset + 3] : (byte)0;
        return b0 | (b1 << 8) | (b2 << 16) | (b3 << 24);
    }
}
