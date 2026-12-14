using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads the values of one result column out of the Arrow array of the current batch.
/// </summary>
/// <remarks>
/// One instance serves the whole result: <see cref="Bind"/> points it at the next batch's array. Every read
/// takes a row index into that array and assumes the caller validated it. A converter implements
/// <see cref="IValueReader{T}"/> for each CLR type its column can be read as, and <see cref="Get{T}"/> reads
/// through it; <see cref="GetBytes"/> and <see cref="GetChars"/> copy into a caller's buffer instead.
/// A converter that overrides <see cref="Text"/> gets <c>GetString</c>, <see cref="GetChars"/> and
/// <see cref="GetBytes"/> from that text. The text of the last row read, and its bytes, are kept until the
/// next row or <see cref="Unbind"/>, so a value copied in chunks is encoded once.
/// </remarks>
internal abstract class ColumnConverter
{
    private IArrowArray? _array;
    private int _cachedRow = -1;
    private string? _cachedText;
    private byte[]? _cachedBytes;

    /// <param name="snowflakeType">The column's Snowflake type, reported in conversion errors.</param>
    /// <param name="options">Whether the result reads with the default conversions or the previous driver's.</param>
    private protected ColumnConverter(string snowflakeType, ConversionOptions options)
    {
        SnowflakeType = snowflakeType;
        Options = options;
    }

    /// <summary>The CLR type <see cref="GetValue"/> returns for a non-NULL value.</summary>
    internal abstract Type FieldType { get; }

    /// <summary>The column's Snowflake type in upper case, for example <c>FIXED</c>.</summary>
    internal string SnowflakeType { get; }

    internal ConversionOptions Options { get; }

    /// <summary>
    /// <see cref="ConversionMode.Default"/>, or the previous driver's conversions for a JSON or an Arrow result.
    /// A converter that differs in all three uses this; one that differs in one uses <see cref="IsOldJson"/>
    /// or <see cref="IsOldArrow"/>.
    /// </summary>
    protected ConversionMode Mode => Options.Mode;

    /// <summary>Whether the result reads with the previous driver's conversions, for either result format.</summary>
    protected bool IsOld => Mode != ConversionMode.Default;

    /// <summary>Whether the result reads with the previous driver's conversions for a JSON result.</summary>
    protected bool IsOldJson => Mode == ConversionMode.OldJson;

    /// <summary>Whether the result reads with the previous driver's conversions for an Arrow result.</summary>
    protected bool IsOldArrow => Mode == ConversionMode.OldArrow;

    /// <summary>
    /// Points the converter at <paramref name="array"/>, the column's data in a new batch. Throws an
    /// internal error when the Arrow type is not one sf_core sends for this column.
    /// </summary>
    internal void Bind(IArrowArray array)
    {
        Unbind();
        OnBind(array);
        _array = array;
    }

    /// <summary>Detaches the converter from the array of a batch that is being released.</summary>
    internal void Unbind()
    {
        _array = null;
        _cachedRow = -1;
        _cachedText = null;
        _cachedBytes = null;
        OnUnbind();
    }

    /// <summary>Whether the value at <paramref name="row"/> is NULL.</summary>
    internal bool IsNull(int row) => _array?.IsNull(row) ?? true;

    /// <summary>
    /// What <see cref="System.Data.Common.DbDataReader.IsDBNull"/> reports for <paramref name="row"/>: the null
    /// bitmap, unless a converter overrides it. The previous driver's Arrow result builds the value to answer,
    /// so a converter whose old Arrow value can fail to build throws here.
    /// </summary>
    internal virtual bool IsDbNull(int row) => IsNull(row);

    /// <summary>The value at <paramref name="row"/> in its natural CLR type, or <see cref="DBNull.Value"/>.</summary>
    internal virtual object GetValue(int row) => IsNull(row) ? DBNull.Value : GetNonNullValue(row);

    /// <summary>
    /// The value at <paramref name="row"/> as <typeparamref name="T"/>. Read as <see cref="object"/> it is
    /// <see cref="GetValue"/>: the natural CLR type, or <see cref="DBNull.Value"/>. Any other
    /// <typeparamref name="T"/> is read through the converter's <see cref="IValueReader{T}"/>, which, being
    /// covariant, also serves a base type or interface of a type the converter reads; a
    /// <typeparamref name="T"/> the column cannot be read as throws <see cref="ConversionNotSupported"/>, or the NULL
    /// error when the value is NULL.
    /// </summary>
    internal T? Get<T>(int row)
    {
        if (typeof(T) == typeof(object))
            return (T)GetValue(row);

        if (this is IValueReader<T> reader)
            return reader.Read(row);

        ThrowIfNull(row, typeof(T));
        throw ConversionNotSupported(typeof(T));
    }

    /// <summary>
    /// Copies the bytes of <see cref="Text"/> at <paramref name="row"/>, following
    /// <see cref="System.Data.Common.DbDataReader.GetBytes"/>. The bytes are UTF-8, except for the previous
    /// driver's Arrow result, which is ASCII with a character outside ASCII replaced by <c>?</c>. NULL copies
    /// nothing for the previous driver's Arrow result and is a conversion error otherwise. The caller has
    /// validated the offsets and <paramref name="length"/> against <paramref name="buffer"/>.
    /// </summary>
    internal virtual long GetBytes(int row, long dataOffset, byte[]? buffer, int bufferOffset, int length) =>
        IsNull(row)
            ? NullBytes(dataOffset, buffer, bufferOffset, length)
            : CopyBytes(CachedBytes(ReadText(row, typeof(byte[]))), dataOffset, buffer, bufferOffset, length);

    /// <summary>
    /// Copies the characters of <see cref="Text"/> at <paramref name="row"/>, following
    /// <see cref="System.Data.Common.DbDataReader.GetChars"/>. NULL copies nothing for the previous driver's
    /// Arrow result and is a conversion error otherwise. The caller has validated the offsets and
    /// <paramref name="length"/> against <paramref name="buffer"/>.
    /// </summary>
    internal virtual long GetChars(int row, long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        IsNull(row)
            ? NullChars(dataOffset, buffer, bufferOffset, length)
            : CopyChars(ReadText(row, typeof(char[])), dataOffset, buffer, bufferOffset, length);

    /// <summary>
    /// The text <c>GetString</c> returns for the non-NULL value at <paramref name="row"/>, or null when the
    /// column has no text form.
    /// </summary>
    protected virtual string? Text(int row) => null;

    /// <summary>
    /// The text at <paramref name="row"/>, or null when the value is NULL. A column with no text form is a
    /// conversion error.
    /// </summary>
    protected string? TextOrNull(int row) => IsNull(row) ? null : ReadText(row, typeof(string));

    /// <summary>
    /// The text at <paramref name="row"/>. NULL, and a column with no text form, are conversion errors naming
    /// <paramref name="target"/>.
    /// </summary>
    protected string ReadText(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (_cachedRow == row && _cachedText is not null)
            return _cachedText;

        var text = Text(row) ?? throw ConversionNotSupported(target);
        _cachedRow = row;
        _cachedText = text;
        _cachedBytes = null;
        return text;
    }

    /// <summary>
    /// The text as one character. Default mode requires exactly one UTF-16 unit. The previous driver's
    /// conversions return the first unit of any non-empty text. Empty text is a conversion error.
    /// </summary>
    protected char TextAsChar(int row)
    {
        var text = ReadText(row, typeof(char));
        if (text.Length == 1 || (IsOld && text.Length > 0))
            return text[0];

        throw ConversionFailed(typeof(char));
    }

    /// <summary>The text parsed as a <see cref="double"/> with the invariant culture.</summary>
    protected double TextAsDouble(int row)
    {
        var text = ReadText(row, typeof(double));
        return double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var value)
            ? value
            : throw ConversionFailed(typeof(double));
    }

    /// <summary>
    /// The text parsed as a <see cref="float"/> with the invariant culture. NaN and infinities pass through.
    /// A finite value outside the <see cref="float"/> range is a conversion error in default mode and an
    /// infinity with the previous driver's conversions.
    /// </summary>
    protected float TextAsSingle(int row)
    {
        var text = ReadText(row, typeof(float));
        var parsedFloat = float.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var value);
        if (!double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var wide))
            return parsedFloat ? value : throw ConversionFailed(typeof(float));

        if (IsFinite(wide))
        {
            var narrowed = (float)wide;
            if (!IsOld && !IsFinite(narrowed))
                throw ConversionFailed(typeof(float));

            return narrowed;
        }

        return parsedFloat ? value : throw ConversionFailed(typeof(float));
    }

    /// <summary>The text parsed as a <see cref="Guid"/>.</summary>
    protected Guid TextAsGuid(int row)
    {
        var text = ReadText(row, typeof(Guid));
        return Guid.TryParse(text, out var value) ? value : throw ConversionFailed(typeof(Guid));
    }

    /// <summary>
    /// Copies <paramref name="source"/> following <see cref="System.Data.Common.DbDataReader.GetBytes"/>, as the
    /// previous driver does: a null <paramref name="buffer"/> returns the length of <paramref name="source"/>
    /// and ignores <paramref name="dataOffset"/>, an offset at the end copies nothing, and an offset past the
    /// end throws <see cref="ArgumentException"/>. The caller has checked that <paramref name="dataOffset"/>
    /// is not negative.
    /// </summary>
    protected static long CopyBytes(ReadOnlySpan<byte> source, long dataOffset, byte[]? buffer, int bufferOffset, int length) =>
        Copy(source, dataOffset, buffer, bufferOffset, length);

    /// <summary>
    /// Copies <paramref name="source"/> following <see cref="System.Data.Common.DbDataReader.GetChars"/>, with the
    /// same offset rules as <see cref="CopyBytes"/>.
    /// </summary>
    protected static long CopyChars(string source, long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        Copy(source.AsSpan(), dataOffset, buffer, bufferOffset, length);

    /// <summary>
    /// The number of elements a copy into a non-null buffer writes from a value of
    /// <paramref name="sourceLength"/> elements, with the offset rules of <see cref="CopyBytes"/>.
    /// </summary>
    protected static int CopyCount(long sourceLength, long dataOffset, int length)
    {
        if (dataOffset < 0)
            throw new ArgumentOutOfRangeException(nameof(dataOffset));

        if (dataOffset > sourceLength)
            throw new ArgumentException("The offset must not be past the end of the value.", nameof(dataOffset));

        return (int)Math.Min(length, sourceLength - dataOffset);
    }

    /// <summary>
    /// Checks the Arrow type of <paramref name="array"/> and captures the typed view the reads use.
    /// </summary>
    protected abstract void OnBind(IArrowArray array);

    /// <summary>Drops the converter's typed references to the array of the batch being released.</summary>
    protected virtual void OnUnbind()
    {
    }

    /// <summary>The value at <paramref name="row"/>, which is not NULL, in <see cref="FieldType"/>.</summary>
    protected abstract object GetNonNullValue(int row);

    /// <summary>
    /// The exception <see cref="Get{T}"/>, <see cref="GetBytes"/> and <see cref="GetChars"/> throw for a target type
    /// the column cannot be read as: <see cref="ConversionFailed"/> unless a converter overrides it.
    /// </summary>
    protected virtual Exception ConversionNotSupported(Type target) => ConversionFailed(target);

    /// <summary>
    /// The <see cref="SFError.INVALID_DATA_CONVERSION"/> carrier for a value that cannot be read as
    /// <paramref name="target"/>, with the failure the conversion raised, if any, as its cause.
    /// </summary>
    protected SnowflakeDriverException ConversionFailed(Type target, Exception? cause = null) =>
        new(SFError.INVALID_DATA_CONVERSION, null, cause, "[value hidden]", SnowflakeType, target.Name);

    /// <summary>
    /// Throws a conversion error naming <paramref name="target"/> when the value at <paramref name="row"/> is NULL.
    /// </summary>
    protected void ThrowIfNull(int row, Type target)
    {
        if (IsNull(row))
            throw NullFailure(target);
    }

    /// <summary>The internal error <see cref="OnBind"/> throws for an Arrow type sf_core does not send for the column.</summary>
    protected SnowflakeDriverException UnexpectedArrowType(IArrowArray array) =>
        new(SFError.INTERNAL_ERROR, null, $"Unexpected Arrow type {array.Data.DataType.Name} for a {SnowflakeType} column.");

    private long NullBytes(long dataOffset, byte[]? buffer, int bufferOffset, int length) =>
        IsOldArrow
            ? CopyBytes(ReadOnlySpan<byte>.Empty, dataOffset, buffer, bufferOffset, length)
            : throw NullFailure(typeof(byte[]));

    private long NullChars(long dataOffset, char[]? buffer, int bufferOffset, int length) =>
        IsOldArrow
            ? CopyChars(string.Empty, dataOffset, buffer, bufferOffset, length)
            : throw NullFailure(typeof(char[]));

    private SnowflakeDriverException NullFailure(Type target) =>
        new(SFError.INVALID_DATA_CONVERSION, null, "NULL", SnowflakeType, target.Name);

    private byte[] CachedBytes(string text)
    {
        if (_cachedBytes is not null)
            return _cachedBytes;

        var encoding = IsOldArrow ? Encoding.ASCII : Encoding.UTF8;
        _cachedBytes = encoding.GetBytes(text);
        return _cachedBytes;
    }

    private static long Copy<T>(ReadOnlySpan<T> source, long dataOffset, T[]? buffer, int bufferOffset, int length)
    {
        if (buffer is null)
            return source.Length;

        var count = CopyCount(source.Length, dataOffset, length);
        source.Slice((int)dataOffset, count).CopyTo(buffer.AsSpan(bufferOffset));
        return count;
    }

    private static bool IsFinite(double value) => !double.IsNaN(value) && !double.IsInfinity(value);

    private static bool IsFinite(float value) => !float.IsNaN(value) && !float.IsInfinity(value);
}
