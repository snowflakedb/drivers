using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a DATE column.
/// </summary>
/// <remarks>
/// <para>
/// The column arrives as Date32, the days since 1 January 1970. The value is a <see cref="DateTime"/> at midnight
/// with <see cref="DateTimeKind.Unspecified"/>.
/// </para>
/// <para>
/// Read as <see cref="string"/>, the value is the date in <see cref="ConversionOptions.DateOutputFormat"/>, rendered
/// by <see cref="SnowflakeDateFormat"/> in every culture, for example <c>17-May-2013</c> for <c>DD-MON-YYYY</c>.
/// Without a session format the text is that of <c>YYYY-MM-DD</c>. <see cref="ColumnConverter.GetBytes"/> and
/// <see cref="ColumnConverter.GetChars"/> copy that text, and <see cref="char"/> is a conversion error because the
/// text is longer than one character. A NULL value read as <see cref="string"/> is null.
/// </para>
/// <para>
/// The numeric and <see cref="bool"/> readers read the day count, for example <c>19724</c> for 2024-01-02 and
/// <c>-1</c> for 1969-12-31. The integer readers need a day count that fits the target. <see cref="bool"/> is true
/// when the day count starts with <c>1</c>. A NULL value read as any type other than <see cref="string"/> is a
/// conversion error.
/// </para>
/// <para>
/// Old-conversions mode follows the previous driver for the result shape. <see cref="string"/> is the .NET custom
/// format the previous driver makes from the session format by turning every <c>Y</c> into <c>y</c>, every <c>m</c>
/// into <c>M</c> and every <c>D</c> into <c>d</c>, in the current culture. A culture with another calendar writes
/// another year, for example <c>2567-01-02</c> for 2024-01-02 in th-TH. Where that format is not a valid .NET format,
/// which made the previous driver throw, the text is the default-mode text. <see cref="char"/> is the first
/// character of that text, but <see cref="ColumnConverter.GetBytes"/> and <see cref="ColumnConverter.GetChars"/>
/// copy other text: the day count for a JSON result, and the <see cref="DateTime"/> in the current culture for an
/// Arrow result. For an Arrow result the numeric, <see cref="bool"/> and <see cref="char"/> readers are conversion
/// errors.
/// </para>
/// </remarks>
internal sealed class DateColumnConverter :
    ColumnConverter,
    IValueReader<DateTime>,
    IValueReader<string>,
    IValueReader<char>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<bool>,
    IValueReader<Guid>
{
    private const string DefaultOutputFormat = "YYYY-MM-DD";

    private static readonly DateTime Epoch = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);

    private readonly SnowflakeDateFormat _outputFormat;

    private string? _oldOutputFormat;

    private Date32Array? _values;

    internal DateColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.DATE), options)
    {
        var format = options.DateOutputFormat ?? DefaultOutputFormat;
        _outputFormat = SnowflakeDateFormat.Compile(format);
        if (IsOld)
            _oldOutputFormat = format.Replace("Y", "y").Replace("m", "M").Replace("D", "d");
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.DATE, scale: 0);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        return Value(row);
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        return IsOldArrow ? throw ConversionFailed(typeof(char)) : TextAsChar(row);
    }

    decimal IValueReader<decimal>.Read(int row) => Days(row, typeof(decimal));

    double IValueReader<double>.Read(int row) => Days(row, typeof(double));

    float IValueReader<float>.Read(int row) => Days(row, typeof(float));

    long IValueReader<long>.Read(int row) => Days(row, typeof(long));

    int IValueReader<int>.Read(int row) => Days(row, typeof(int));

    short IValueReader<short>.Read(int row)
    {
        var days = Days(row, typeof(short));
        return days is >= short.MinValue and <= short.MaxValue
            ? (short)days
            : throw ConversionFailed(typeof(short));
    }

    byte IValueReader<byte>.Read(int row)
    {
        var days = Days(row, typeof(byte));
        return days is >= byte.MinValue and <= byte.MaxValue
            ? (byte)days
            : throw ConversionFailed(typeof(byte));
    }

    bool IValueReader<bool>.Read(int row) => Days(row, typeof(bool)).ToString(CultureInfo.InvariantCulture)[0] == '1';

    Guid IValueReader<Guid>.Read(int row)
    {
        ThrowIfNull(row, typeof(Guid));
        throw ConversionFailed(typeof(Guid));
    }

    internal override long GetBytes(int row, long dataOffset, byte[]? buffer, int bufferOffset, int length)
    {
        if (Mode == ConversionMode.Default || IsNull(row))
            return base.GetBytes(row, dataOffset, buffer, bufferOffset, length);

        var encoding = Mode == ConversionMode.OldArrow ? Encoding.ASCII : Encoding.UTF8;
        return CopyBytes(encoding.GetBytes(OldCopyText(row)), dataOffset, buffer, bufferOffset, length);
    }

    internal override long GetChars(int row, long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        Mode == ConversionMode.Default || IsNull(row)
            ? base.GetChars(row, dataOffset, buffer, bufferOffset, length)
            : CopyChars(OldCopyText(row), dataOffset, buffer, bufferOffset, length);

    protected override string Text(int row) => IsOld ? OldText(Value(row)) : _outputFormat.Format(Value(row));

    protected override void OnUnbind() => _values = null;

    protected override void OnBind(IArrowArray array) =>
        _values = array as Date32Array ?? throw UnexpectedArrowType(array);

    protected override object GetNonNullValue(int row) => Value(row);

    private DateTime Value(int row) => Epoch.AddDays(_values!.Values[row]);

    private string OldText(DateTime value)
    {
        if (_oldOutputFormat is not null)
        {
            try
            {
                return value.ToString(_oldOutputFormat, CultureInfo.CurrentCulture);
            }
            catch (FormatException)
            {
                // Whether a .NET custom format is valid does not depend on the value, so the rest of the result
                // skips it.
                _oldOutputFormat = null;
            }
        }

        return _outputFormat.Format(value);
    }

    private string OldCopyText(int row) => Mode == ConversionMode.OldJson
        ? _values!.Values[row].ToString(CultureInfo.InvariantCulture)
        : Value(row).ToString(CultureInfo.CurrentCulture);

    private int Days(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow)
            throw ConversionFailed(target);

        return _values!.Values[row];
    }
}
