using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TEXT column.
/// </summary>
/// <remarks>
/// Reading the text as a number parses it with the invariant culture; text that does not parse, or a number
/// outside the target type's range, is a conversion error. Read as <see cref="string"/> a NULL value is null;
/// read as any other type it is a conversion error. <see cref="ColumnConverter.GetBytes"/> copies the text's bytes.
/// </remarks>
// TODO(SNOW-4483010) future milestone: parse numbers with the culture the client configures instead of always the invariant one.
// TODO(SNOW-4483010) future milestone: read DATE, TIME and TIMESTAMP text as DateTime once the temporal types are read.
internal sealed class TextColumnConverter :
    ColumnConverter,
    IValueReader<string>,
    IValueReader<char>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<Guid>
{
    private StringArray? _strings;

    internal TextColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.TEXT), options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TEXT, scale: 0);

    /// <summary>The text at <paramref name="row"/>, or null when the value is NULL.</summary>
    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row) => TextAsChar(row);

    long IValueReader<long>.Read(int row)
    {
        var text = ReadText(row, typeof(long));
        return long.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(long));
    }

    int IValueReader<int>.Read(int row)
    {
        var text = ReadText(row, typeof(int));
        return int.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(int));
    }

    short IValueReader<short>.Read(int row)
    {
        var text = ReadText(row, typeof(short));
        return short.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(short));
    }

    byte IValueReader<byte>.Read(int row)
    {
        var text = ReadText(row, typeof(byte));
        return byte.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(byte));
    }

    decimal IValueReader<decimal>.Read(int row)
    {
        var text = ReadText(row, typeof(decimal));
        return decimal.TryParse(text, NumberStyles.Number | NumberStyles.AllowExponent, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(decimal));
    }

    double IValueReader<double>.Read(int row) => TextAsDouble(row);

    float IValueReader<float>.Read(int row) => TextAsSingle(row);

    Guid IValueReader<Guid>.Read(int row) => TextAsGuid(row);

    protected override string? Text(int row) => _strings!.GetString(row);

    protected override void OnUnbind() => _strings = null;

    protected override void OnBind(IArrowArray array) =>
        _strings = array as StringArray ?? throw UnexpectedArrowType(array);

    protected override object GetNonNullValue(int row) => ReadText(row, typeof(string));
}
