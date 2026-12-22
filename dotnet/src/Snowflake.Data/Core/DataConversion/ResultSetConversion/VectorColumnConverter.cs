using System.Globalization;
using System.Text;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a VECTOR column.
/// </summary>
/// <remarks>
/// The column arrives as a fixed-size list of 32-bit integers for VECTOR(INT) or of floats for VECTOR(FLOAT).
/// <see cref="ColumnConverter.GetValue"/> and the <see cref="string"/> reader return the elements as text:
/// <c>[1,2,3]</c>, with each float written with six decimals as Snowflake writes it in a JSON result. The
/// <see cref="int"/>, <see cref="long"/>, <see cref="short"/>, <see cref="ushort"/>, <see cref="byte"/> and
/// <see cref="sbyte"/> array readers and their nullable forms read a VECTOR(INT), and read a VECTOR(FLOAT) whose
/// elements are all whole numbers inside the type. The <see cref="float"/> and <see cref="double"/> array readers
/// and their nullable forms read a VECTOR(FLOAT) from each element's six-decimal text, like the <see cref="decimal"/>
/// readers below. The <see cref="decimal"/>, nullable
/// <see cref="decimal"/> and <see cref="object"/> array readers read it with the invariant culture: an <see cref="object"/> element is a <see cref="decimal"/>, or a
/// <see cref="double"/> when the double's text has an exponent. An element that does not fit the array type is a
/// <see cref="SFError.STRUCTURED_TYPE_READ_ERROR"/> whose path names the element. Any other array type is a
/// <see cref="SFError.STRUCTURED_TYPE_READ_DETAILED_ERROR"/> on a VECTOR(INT) and a
/// <see cref="SFError.STRUCTURED_TYPE_READ_ERROR"/> on a VECTOR(FLOAT).
/// A NULL value reads as a null array. Read as <see cref="char"/>, the value is a conversion error unless the text is
/// one character, which it never is. Read as <see cref="bool"/>, the value is a conversion error.
/// Old-conversions mode writes the text the previous driver wrote for the result shape: the JSON text for a
/// JSON result, and for an Arrow result each element in the current culture, a float with the culture's
/// six-decimal number format unless its text has an exponent. Read as an array, each float element is the
/// value of the previous driver's text, read with the invariant culture. The mode also reads the array types the
/// previous driver read: a VECTOR(INT) as an integer type, never a VECTOR(FLOAT), and a VECTOR(FLOAT) as
/// <see cref="decimal"/>, where an element whose <see cref="double"/> text has an exponent is a
/// <see cref="SFError.STRUCTURED_TYPE_READ_ERROR"/> with the context the previous driver wrote. Read as
/// <see cref="char"/>, the value is the first character, and a JSON result reads as <see cref="bool"/> false.
/// </remarks>
internal sealed class VectorColumnConverter :
    ColumnConverter,
    IValueReader<string>,
    IValueReader<char>,
    IValueReader<bool>,
    IValueReader<int[]>,
    IValueReader<long[]>,
    IValueReader<float[]>,
    IValueReader<double[]>,
    IValueReader<short[]>,
    IValueReader<ushort[]>,
    IValueReader<byte[]>,
    IValueReader<sbyte[]>,
    IValueReader<int?[]>,
    IValueReader<long?[]>,
    IValueReader<short?[]>,
    IValueReader<ushort?[]>,
    IValueReader<byte?[]>,
    IValueReader<sbyte?[]>,
    IValueReader<float?[]>,
    IValueReader<double?[]>,
    IValueReader<decimal[]>,
    IValueReader<decimal?[]>,
    IValueReader<object[]>
{
    private const NumberStyles OldDecimalStyle = NumberStyles.AllowLeadingSign | NumberStyles.AllowDecimalPoint;

    /// <summary>
    /// The invariant text of a float whose magnitude is at least this value has no exponent on every runtime, so it
    /// reads from its six-decimal text without formatting the float first.
    /// </summary>
    private const float SmallestWithoutExponent = 0.001f;

    private readonly StringBuilder _text = new();
    private Int32Array? _ints;
    private FloatArray? _floats;
    private int _dimension;
    private int _rowOffset;

    internal VectorColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.VECTOR), options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.VECTOR, scale: 0);

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row) => TextAsChar(row);

    bool IValueReader<bool>.Read(int row)
    {
        ThrowIfNull(row, typeof(bool));
        return IsOldJson ? false : throw ConversionFailed(typeof(bool));
    }

    int[]? IValueReader<int[]>.Read(int row)
    {
        if (IsNull(row))
            return null;

        return _ints is null
            ? IntegerArray(row, typeof(int[]), static value => checked((int)value))
            : IntValues(row, typeof(int[])).ToArray();
    }

    long[]? IValueReader<long[]>.Read(int row) => IsNull(row) ? null : IntegerArray(row, typeof(long[]), static value => value);

    float[]? IValueReader<float[]>.Read(int row) => SixDecimalArray(row, typeof(float[]), static element => (float)element);

    double[]? IValueReader<double[]>.Read(int row) => SixDecimalArray(row, typeof(double[]), static element => element);

    short[]? IValueReader<short[]>.Read(int row) => IntegerArray(row, typeof(short[]), static value => checked((short)value));

    ushort[]? IValueReader<ushort[]>.Read(int row) => IntegerArray(row, typeof(ushort[]), static value => checked((ushort)value));

    byte[]? IValueReader<byte[]>.Read(int row) => IntegerArray(row, typeof(byte[]), static value => checked((byte)value));

    sbyte[]? IValueReader<sbyte[]>.Read(int row) => IntegerArray(row, typeof(sbyte[]), static value => checked((sbyte)value));

    int?[]? IValueReader<int?[]>.Read(int row) => IntegerArray(row, typeof(int?[]), static value => (int?)checked((int)value));

    long?[]? IValueReader<long?[]>.Read(int row) => IntegerArray(row, typeof(long?[]), static value => (long?)value);

    short?[]? IValueReader<short?[]>.Read(int row) => IntegerArray(row, typeof(short?[]), static value => (short?)checked((short)value));

    ushort?[]? IValueReader<ushort?[]>.Read(int row) => IntegerArray(row, typeof(ushort?[]), static value => (ushort?)checked((ushort)value));

    byte?[]? IValueReader<byte?[]>.Read(int row) => IntegerArray(row, typeof(byte?[]), static value => (byte?)checked((byte)value));

    sbyte?[]? IValueReader<sbyte?[]>.Read(int row) => IntegerArray(row, typeof(sbyte?[]), static value => (sbyte?)checked((sbyte)value));

    float?[]? IValueReader<float?[]>.Read(int row) => SixDecimalArray(row, typeof(float?[]), static element => (float?)(float)element);

    double?[]? IValueReader<double?[]>.Read(int row) => SixDecimalArray(row, typeof(double?[]), static element => (double?)element);

    decimal[]? IValueReader<decimal[]>.Read(int row) => SixDecimalArray(row, typeof(decimal[]), DecimalElement);

    decimal?[]? IValueReader<decimal?[]>.Read(int row) => SixDecimalArray(row, typeof(decimal?[]), element => (decimal?)DecimalElement(element));

    object[]? IValueReader<object[]>.Read(int row) => SixDecimalArray(row, typeof(object[]), ObjectElement);

    protected override void OnBind(IArrowArray array)
    {
        if (array is not FixedSizeListArray list)
            throw UnexpectedArrowType(array);

        switch (list.Values)
        {
            case Int32Array ints:
                _ints = ints;
                break;
            case FloatArray floats:
                _floats = floats;
                break;
            default:
                throw UnexpectedArrowType(array);
        }

        _rowOffset = list.Offset;
        _dimension = ((FixedSizeListType)list.Data.DataType).ListSize;
    }

    protected override void OnUnbind()
    {
        _ints = null;
        _floats = null;
        _dimension = 0;
        _rowOffset = 0;
    }

    protected override object GetNonNullValue(int row) => ReadText(row, typeof(string));

    protected override string Text(int row)
    {
        _text.Clear().Append('[');
        if (_ints is { } ints)
            AppendInts(ints.Values.Slice(FirstElement(row), _dimension));
        else if (_floats is { } floats)
            AppendFloats(floats.Values.Slice(FirstElement(row), _dimension));

        return _text.Append(']').ToString();
    }

    protected override Exception ConversionNotSupported(Type target)
    {
        if (!target.IsArray)
            return ConversionFailed(target);

        return _floats is null
            ? new SnowflakeDriverException(
                SFError.STRUCTURED_TYPE_READ_DETAILED_ERROR,
                null,
                "when reading path $[0]",
                $"Could not read fixed type into {target.GetElementType()}")
            : StructuredReadFailed("when getting an array");
    }

    private Exception ElementNotReadable(int index) =>
        StructuredReadFailed(_floats is not null && IsOld ? "when getting an array" : $"when reading path $[{index}]");

    private static SnowflakeDriverException StructuredReadFailed(string context) =>
        new(SFError.STRUCTURED_TYPE_READ_ERROR, null, context);

    private ReadOnlySpan<int> IntValues(int row, Type target) =>
        _ints is { } ints ? ints.Values.Slice(FirstElement(row), _dimension) : throw ConversionNotSupported(target);

    private ReadOnlySpan<float> FloatValues(int row, Type target) =>
        _floats is { } floats ? floats.Values.Slice(FirstElement(row), _dimension) : throw ConversionNotSupported(target);

    private T[]? IntegerArray<T>(int row, Type target, Func<long, T> element)
    {
        if (IsNull(row))
            return null;

        var index = 0;
        try
        {
            if (_ints is { } ints)
            {
                var values = ints.Values.Slice(FirstElement(row), _dimension);
                var result = new T[values.Length];
                for (; index < values.Length; index++)
                    result[index] = element(values[index]);

                return result;
            }

            if (_floats is { } floats && !IsOld)
            {
                var values = floats.Values.Slice(FirstElement(row), _dimension);
                var result = new T[values.Length];
                for (; index < values.Length; index++)
                    result[index] = element(WholeNumber(values[index]));

                return result;
            }
        }
        catch (OverflowException)
        {
            throw ElementNotReadable(index);
        }

        throw ConversionNotSupported(target);
    }

    private static long WholeNumber(float value) =>
        value >= (float)long.MinValue && value < -(float)long.MinValue && value == Math.Floor(value)
            ? (long)value
            : throw new OverflowException();

    private T[]? SixDecimalArray<T>(int row, Type target, Func<double, T> element)
    {
        if (IsNull(row))
            return null;

        var values = FloatValues(row, target);
        var result = new T[values.Length];
        var index = 0;
        try
        {
            for (; index < values.Length; index++)
                result[index] = element(TextElement(values[index]));
        }
        catch (Exception e) when (e is FormatException or OverflowException)
        {
            throw ElementNotReadable(index);
        }

        return result;
    }

    private double TextElement(float value)
    {
        var element = IsOldArrow ? OldArrowElement(value) : IsOldJson ? SixDecimalFormat.Value(value) : DefaultElement(value);
        return element == 0d ? 0d : element;
    }

    private static double DefaultElement(float value)
    {
        if (value == 0f || !(Math.Abs(value) < SmallestWithoutExponent))
            return SixDecimalFormat.Value(value);

        var text = value.ToString(CultureInfo.InvariantCulture);
        return HasExponent(text) ? double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture) : SixDecimalFormat.Value(value);
    }

    private static double OldArrowElement(float value)
    {
        var shown = OldShownFloat(value);
        var text = shown.ToString(CultureInfo.InvariantCulture);
        return double.Parse(HasExponent(text) ? text : shown.ToString("F6", CultureInfo.InvariantCulture), NumberStyles.Float, CultureInfo.InvariantCulture);
    }

    private decimal DecimalElement(double element)
    {
        var text = element.ToString(CultureInfo.InvariantCulture);
        return decimal.Parse(text, IsOld ? OldDecimalStyle : NumberStyles.Float, CultureInfo.InvariantCulture);
    }

    private static object ObjectElement(double element)
    {
        var text = element.ToString(CultureInfo.InvariantCulture);
        return HasExponent(text) ? element : decimal.Parse(text, OldDecimalStyle, CultureInfo.InvariantCulture);
    }

    private void AppendInts(ReadOnlySpan<int> values)
    {
        if (IsOldArrow)
        {
            var culture = CultureInfo.CurrentCulture;
            for (var i = 0; i < values.Length; i++)
                AppendSeparator(i).Append(values[i].ToString(culture));

            return;
        }

        for (var i = 0; i < values.Length; i++)
            InvariantDigits.Append(AppendSeparator(i), values[i]);
    }

    private void AppendFloats(ReadOnlySpan<float> values)
    {
        if (IsOldArrow)
        {
            var culture = CultureInfo.CurrentCulture;
            for (var i = 0; i < values.Length; i++)
                AppendOldArrowFloat(AppendSeparator(i), values[i], culture);

            return;
        }

        for (var i = 0; i < values.Length; i++)
            SixDecimalFormat.Append(AppendSeparator(i), values[i]);
    }

    private static void AppendOldArrowFloat(StringBuilder text, float value, CultureInfo culture)
    {
        var shown = OldShownFloat(value);
        var shownText = shown.ToString(culture);
        text.Append(HasExponent(shownText) ? shownText : shown.ToString("N6", culture));
    }

    private static float OldShownFloat(float value) =>
        float.Parse(value.ToString(CultureInfo.InvariantCulture), NumberStyles.Float, CultureInfo.InvariantCulture);

    private StringBuilder AppendSeparator(int index) => index == 0 ? _text : _text.Append(',');

    private static bool HasExponent(string text) => text.IndexOf('E') >= 0;

    private int FirstElement(int row) => (_rowOffset + row) * _dimension;
}
