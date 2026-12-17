using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a semi-structured column, whose value is the server's JSON text.
/// </summary>
/// <remarks>
/// The text is what the server sends, which today is pretty-printed, keeps the quotes of a string, and prints an
/// undefined array element as <c>undefined</c>. The value, <c>GetString</c>, and the copy getters return that
/// text unchanged. The other getters read the text as <see cref="TextColumnConverter"/> reads a TEXT value, in
/// every mode, with two exceptions. <see cref="DateTime"/> is read only by old-conversions mode for an Arrow
/// result, which parses the text with the current culture, and is a conversion error otherwise. <see cref="TimeSpan"/> is not read at all. A JSON string keeps
/// its quotes, so it never parses as a <see cref="Guid"/>; a JSON integer of 32 digits does. Conversion errors
/// name the column's Snowflake type.
/// </remarks>
internal sealed class SemiStructuredColumnConverter :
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
    IValueReader<DateTime>
{
    private readonly SFDataType _type;
    private readonly TextColumnConverter _text;

    /// <param name="type">The column's Snowflake type, for example <see cref="SFDataType.VARIANT"/>.</param>
    /// <param name="options">Whether the result reads with the default conversions or the previous driver's.</param>
    internal SemiStructuredColumnConverter(SFDataType type, ConversionOptions options)
        : base(type.ToString(), options)
    {
        _type = type;
        _text = new TextColumnConverter(type, options);
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(_type, scale: 0);

    string? IValueReader<string>.Read(int row) => _text.Get<string>(row);

    char IValueReader<char>.Read(int row) => _text.Get<char>(row);

    bool IValueReader<bool>.Read(int row) => _text.Get<bool>(row);

    long IValueReader<long>.Read(int row) => _text.Get<long>(row);

    int IValueReader<int>.Read(int row) => _text.Get<int>(row);

    short IValueReader<short>.Read(int row) => _text.Get<short>(row);

    byte IValueReader<byte>.Read(int row) => _text.Get<byte>(row);

    decimal IValueReader<decimal>.Read(int row) => _text.Get<decimal>(row);

    double IValueReader<double>.Read(int row) => _text.Get<double>(row);

    float IValueReader<float>.Read(int row) => _text.Get<float>(row);

    Guid IValueReader<Guid>.Read(int row) => _text.Get<Guid>(row);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        return IsOldArrow && DateTime.TryParse(_text.Get<string>(row), CultureInfo.CurrentCulture, DateTimeStyles.None, out var local)
            ? local
            : throw ConversionFailed(typeof(DateTime));
    }

    internal override long GetBytes(int row, long dataOffset, byte[]? buffer, int bufferOffset, int length) =>
        _text.GetBytes(row, dataOffset, buffer, bufferOffset, length);

    internal override long GetChars(int row, long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        _text.GetChars(row, dataOffset, buffer, bufferOffset, length);

    protected override void OnBind(IArrowArray array) => _text.Bind(array);

    protected override void OnUnbind() => _text.Unbind();

    protected override object GetNonNullValue(int row) => _text.GetValue(row);
}
