using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a BOOLEAN column.
/// </summary>
/// <remarks>
/// The value is a <see cref="bool"/>. Read as an integer or floating type it is 1 for true and 0 for
/// false. It reads as <see cref="string"/> <c>True</c> or <c>False</c>, and
/// <see cref="ColumnConverter.GetBytes"/> and <see cref="ColumnConverter.GetChars"/> copy that text.
/// Old-conversions mode for a JSON result reads the text as <c>1</c> or <c>0</c> and reads
/// <see cref="char"/> as <c>'1'</c> or <c>'0'</c>. Every other mode rejects <see cref="char"/>.
/// A NULL value read as <see cref="string"/> is null. A NULL value read as any other type is a conversion
/// error, except the copy getters in old-conversions mode for an Arrow result, which copy nothing.
/// </remarks>
internal sealed class BooleanColumnConverter :
    ColumnConverter,
    IValueReader<bool>,
    IValueReader<byte>,
    IValueReader<short>,
    IValueReader<int>,
    IValueReader<long>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<char>,
    IValueReader<string>
{
    private const char TrueDigit = '1';
    private const char FalseDigit = '0';
    private const string TrueText = "True";
    private const string FalseText = "False";
    private const string JsonTrueText = "1";
    private const string JsonFalseText = "0";

    private BooleanArray? _values;

    internal BooleanColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.BOOLEAN), options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.BOOLEAN, scale: 0);

    bool IValueReader<bool>.Read(int row)
    {
        ThrowIfNull(row, typeof(bool));
        return Bool(row);
    }

    byte IValueReader<byte>.Read(int row) => (byte)OneOrZero(row, typeof(byte));

    short IValueReader<short>.Read(int row) => (short)OneOrZero(row, typeof(short));

    int IValueReader<int>.Read(int row) => (int)OneOrZero(row, typeof(int));

    long IValueReader<long>.Read(int row) => OneOrZero(row, typeof(long));

    decimal IValueReader<decimal>.Read(int row) => OneOrZero(row, typeof(decimal));

    double IValueReader<double>.Read(int row) => OneOrZero(row, typeof(double));

    float IValueReader<float>.Read(int row) => OneOrZero(row, typeof(float));

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        if (IsOldJson)
            return Bool(row) ? TrueDigit : FalseDigit;

        throw ConversionFailed(typeof(char));
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    protected override string Text(int row)
    {
        if (IsOldJson)
            return Bool(row) ? JsonTrueText : JsonFalseText;

        return Bool(row) ? TrueText : FalseText;
    }

    protected override void OnUnbind() => _values = null;

    protected override void OnBind(IArrowArray array) =>
        _values = array as BooleanArray ?? throw UnexpectedArrowType(array);

    protected override object GetNonNullValue(int row) => Bool(row);

    private bool Bool(int row) => _values?.GetValue(row) ?? throw ConversionFailed(typeof(bool));

    private long OneOrZero(int row, Type target)
    {
        ThrowIfNull(row, target);
        return Bool(row) ? 1 : 0;
    }
}
