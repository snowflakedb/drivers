using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a REAL column.
/// </summary>
/// <remarks>
/// The column arrives as a double. <see cref="ColumnConverter.GetValue"/> and the
/// <see cref="double"/> reader return that double, including NaN, the infinities, and negative zero.
/// Default mode reads an integer only when the double is integral and in range, a <see cref="decimal"/>
/// from the invariant round-trip text, and a <see cref="float"/> by rounding a finite value that stays
/// inside the float range. NaN and the infinities pass through as float. Read as <see cref="string"/>,
/// the value is that round-trip text. Read as <see cref="bool"/>, zero is false, NaN is a conversion
/// error, and every other value is true. Read as <see cref="char"/>, the value is a conversion error.
/// Old-conversions mode returns the previous driver's value for the result shape when that driver returned
/// one, and the default result otherwise.
/// </remarks>
internal sealed class RealColumnConverter :
    ColumnConverter,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<decimal>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<string>,
    IValueReader<bool>,
    IValueReader<char>
{
    private DoubleArray? _values;

    internal RealColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.REAL), options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.REAL, scale: 0);

    double IValueReader<double>.Read(int row)
    {
        ThrowIfNull(row, typeof(double));
        return Value(row);
    }

    float IValueReader<float>.Read(int row)
    {
        ThrowIfNull(row, typeof(float));
        var value = Value(row);
        if (IsFinite(value) && float.IsInfinity((float)value) && (!IsOld || (IsOldJson && FloatingPointParseHelper.OverflowThrows)))
            throw ConversionFailed(typeof(float));

        return (float)value;
    }

    decimal IValueReader<decimal>.Read(int row)
    {
        ThrowIfNull(row, typeof(decimal));
        var value = Value(row);
        return IsOldArrow && TryDecimalCast(value, out var cast)
            ? cast
            : DecimalFromRoundTrip(value);
    }

    long IValueReader<long>.Read(int row) => Integer(row, typeof(long), Convert.ToInt64);

    int IValueReader<int>.Read(int row) => Integer(row, typeof(int), Convert.ToInt32);

    short IValueReader<short>.Read(int row) => Integer(row, typeof(short), Convert.ToInt16);

    byte IValueReader<byte>.Read(int row)
    {
        ThrowIfNull(row, typeof(byte));
        return Exact(Value(row), typeof(byte), Convert.ToByte);
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    bool IValueReader<bool>.Read(int row)
    {
        ThrowIfNull(row, typeof(bool));
        return IsOldJson ? FirstCharIsTrue(Text(row)) : BooleanOf(Value(row));
    }

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        if (IsOldJson)
            return TextAsChar(row);

        throw ConversionFailed(typeof(char));
    }

    protected override void OnBind(IArrowArray array)
    {
        if (array is not DoubleArray values)
            throw UnexpectedArrowType(array);

        _values = values;
    }

    protected override void OnUnbind() => _values = null;

    protected override object GetNonNullValue(int row) => Value(row);

    protected override string Text(int row) => IsOldArrow
        ? Convert.ToString(Value(row), CultureInfo.CurrentCulture)
        : DoubleFormatHelper.ToRoundTripString(Value(row));

    private T Integer<T>(int row, Type target, Func<double, T> convert)
    {
        ThrowIfNull(row, target);
        var value = Value(row);
        return IsOldArrow
            ? InRange(value, target, convert)
            : Exact(value, target, convert);
    }

    private T Exact<T>(double value, Type target, Func<double, T> convert)
    {
        if (!IsIntegral(value))
            throw ConversionFailed(target);

        return InRange(value, target, convert);
    }

    private static bool IsFinite(double value) => !double.IsNaN(value) && !double.IsInfinity(value);

    private static bool IsIntegral(double value) => IsFinite(value) && value == Math.Truncate(value);

    private T InRange<T>(double value, Type target, Func<double, T> convert)
    {
        try
        {
            return convert(value);
        }
        catch (OverflowException ex)
        {
            throw ConversionFailed(target, ex);
        }
    }

    private static bool TryDecimalCast(double value, out decimal result)
    {
        try
        {
            result = (decimal)value;
            return true;
        }
        catch (OverflowException)
        {
            result = 0m;
            return false;
        }
    }

    private decimal DecimalFromRoundTrip(double value)
    {
        if (!IsFinite(value))
            throw ConversionFailed(typeof(decimal));

        var text = DoubleFormatHelper.ToRoundTripString(value);
        if (decimal.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var parsed))
            return parsed;

        if (Math.Abs(value) < 1d)
            return 0m;

        throw ConversionFailed(typeof(decimal));
    }

    private bool BooleanOf(double value)
    {
        if (double.IsNaN(value))
            throw ConversionFailed(typeof(bool));

        return value != 0d;
    }

    private static bool FirstCharIsTrue(string text) => text[0] is '1' or 't' or 'T';

    private double Value(int row) => _values!.Values[row];
}
