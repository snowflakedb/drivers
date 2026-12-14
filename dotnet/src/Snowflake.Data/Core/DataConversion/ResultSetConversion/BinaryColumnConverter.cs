using System.Buffers;
using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a BINARY column.
/// </summary>
/// <remarks>
/// <see cref="ColumnConverter.GetValue"/> is the raw bytes. Read as a string, default mode and an old JSON
/// result are upper-case hexadecimal text, and an old Arrow result is <c>System.Byte[]</c>.
/// <see cref="GetChars"/> copies that hexadecimal text in default mode, decodes the bytes as UTF-8 for an
/// old JSON result, and widens each byte to one char for an old Arrow result. Boolean, char, and number
/// reads fail in default mode and for an old Arrow result. An old JSON result parses the hexadecimal text
/// when the previous driver could, and fails otherwise. A 16-byte value read as a <see cref="Guid"/> is the
/// display order of those bytes in every mode.
/// </remarks>
internal sealed class BinaryColumnConverter :
    ColumnConverter,
    IValueReader<byte[]>,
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
    IValueReader<Guid>,
    IValueReader<DateTime>,
    IValueReader<TimeSpan>
{
    private const string HexDigits = "0123456789ABCDEF";

    private BinaryArray? _values;
    private int _charsRow = -1;
    private string? _chars;

    internal BinaryColumnConverter(ConversionOptions options)
        : base(nameof(SFDataType.BINARY), options)
    {
    }

    private delegate bool ParseHex<T>(string text, out T value);

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.BINARY, scale: 0);

    byte[] IValueReader<byte[]>.Read(int row)
    {
        ThrowIfNull(row, typeof(byte[]));
        return Raw(row).ToArray();
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    char IValueReader<char>.Read(int row) => ReadOldJson(row, static (string text, out char value) =>
    {
        value = text.Length == 0 ? default : text[0];
        return text.Length != 0;
    });

    bool IValueReader<bool>.Read(int row) => ReadOldJson(row, static (string text, out bool value) =>
    {
        value = text.Length != 0 && text[0] is '1' or 't' or 'T';
        return text.Length != 0;
    });

    byte IValueReader<byte>.Read(int row) => ReadOldJson(row, static (string text, out byte value) =>
    {
        var parsed = TryFastParseInt32(text, out var number) && (uint)number <= byte.MaxValue;
        value = parsed ? (byte)number : default;
        return parsed;
    });

    short IValueReader<short>.Read(int row) => ReadOldJson(row, static (string text, out short value) =>
    {
        var parsed = TryFastParseInt32(text, out var number) && (uint)number <= short.MaxValue;
        value = parsed ? (short)number : default;
        return parsed;
    });

    int IValueReader<int>.Read(int row) => ReadOldJson(row, static (string text, out int value) => TryFastParseInt32(text, out value));

    long IValueReader<long>.Read(int row) => ReadOldJson(row, static (string text, out long value) => TryFastParseInt64(text, out value));

    decimal IValueReader<decimal>.Read(int row) => ReadOldJson(row, static (string text, out decimal value) => TryParseDecimal(text, out value));

    double IValueReader<double>.Read(int row) => ReadOldJson(row, static (string text, out double value) =>
        double.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.InvariantCulture, out value));

    float IValueReader<float>.Read(int row) => ReadOldJson(row, static (string text, out float value) =>
        float.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, CultureInfo.InvariantCulture, out value));

    Guid IValueReader<Guid>.Read(int row)
    {
        ThrowIfNull(row, typeof(Guid));
        var bytes = Raw(row);
        if (bytes.Length != 16)
            throw ConversionFailed(typeof(Guid));

        return Guid.Parse(ToUpperHex(bytes));
    }

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        throw ConversionFailed(typeof(DateTime));
    }

    TimeSpan IValueReader<TimeSpan>.Read(int row)
    {
        ThrowIfNull(row, typeof(TimeSpan));
        throw ConversionFailed(typeof(TimeSpan));
    }

    internal override long GetBytes(int row, long dataOffset, byte[]? buffer, int bufferOffset, int length)
    {
        ThrowIfNull(row, typeof(byte[]));
        return CopyBytes(Raw(row), dataOffset, buffer, bufferOffset, length);
    }

    internal override long GetChars(int row, long dataOffset, char[]? buffer, int bufferOffset, int length)
    {
        ThrowIfNull(row, typeof(char[]));
        if (!IsOld)
            return CopyHexChars(Raw(row), dataOffset, buffer, bufferOffset, length);

        return CopyChars(OldChars(row), dataOffset, buffer, bufferOffset, length);
    }

    protected override string? Text(int row) =>
        IsOldArrow ? "System.Byte[]" : ToUpperHex(Raw(row));

    protected override void OnUnbind()
    {
        _values = null;
        _chars = null;
        _charsRow = -1;
    }

    protected override void OnBind(IArrowArray array)
    {
        _values = array as BinaryArray ?? throw UnexpectedArrowType(array);
        _chars = null;
        _charsRow = -1;
    }

    protected override object GetNonNullValue(int row) => Raw(row).ToArray();

    private T ReadOldJson<T>(int row, ParseHex<T> parse)
    {
        if (!IsOldJson)
        {
            ThrowIfNull(row, typeof(T));
            throw ConversionFailed(typeof(T));
        }

        return parse(ReadText(row, typeof(T)), out var value)
            ? value
            : throw ConversionFailed(typeof(T));
    }

    private string OldChars(int row)
    {
        if (_charsRow == row && _chars is not null)
            return _chars;

        var bytes = Raw(row);
        _chars = IsOldJson ? Utf8(bytes) : Widen(bytes);
        _charsRow = row;
        return _chars;
    }

    private ReadOnlySpan<byte> Raw(int row) =>
        (_values ?? throw new InvalidOperationException("BINARY column is not bound.")).GetBytes(row);

    private static string Utf8(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length == 0)
            return string.Empty;

        var rented = ArrayPool<byte>.Shared.Rent(bytes.Length);
        try
        {
            bytes.CopyTo(rented);
            return Encoding.UTF8.GetString(rented, 0, bytes.Length);
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static string Widen(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length == 0)
            return string.Empty;

        var rented = ArrayPool<char>.Shared.Rent(bytes.Length);
        try
        {
            for (var i = 0; i < bytes.Length; i++)
                rented[i] = (char)bytes[i];

            return new string(rented, 0, bytes.Length);
        }
        finally
        {
            ArrayPool<char>.Shared.Return(rented);
        }
    }

    private static string ToUpperHex(ReadOnlySpan<byte> bytes)
    {
        var count = bytes.Length * 2;
        if (count == 0)
            return string.Empty;

        var rented = ArrayPool<char>.Shared.Rent(count);
        try
        {
            for (var i = 0; i < bytes.Length; i++)
            {
                var value = bytes[i];
                rented[2 * i] = HexDigits[value >> 4];
                rented[(2 * i) + 1] = HexDigits[value & 0x0F];
            }

            return new string(rented, 0, count);
        }
        finally
        {
            ArrayPool<char>.Shared.Return(rented);
        }
    }

    private static long CopyHexChars(ReadOnlySpan<byte> bytes, long dataOffset, char[]? buffer, int bufferOffset, int length)
    {
        var hexLength = (long)bytes.Length * 2;
        if (buffer is null)
            return hexLength;

        var count = CopyCount(hexLength, dataOffset, length);
        for (var i = 0; i < count; i++)
        {
            var index = dataOffset + i;
            var value = bytes[(int)(index / 2)];
            var nibble = (index & 1) == 0 ? value >> 4 : value & 0x0F;
            buffer[bufferOffset + i] = HexDigits[nibble];
        }

        return count;
    }

    private static bool TryFastParseInt32(string text, out int result)
    {
        result = 0;
        foreach (var unit in text)
        {
            var digit = unit - '0';
            if (digit < 0 || digit > 9 || (uint)result > 0x7fffffff / 10)
                return false;

            result = (result * 10) + digit;
            if (result < 0)
                return false;
        }

        return true;
    }

    private static bool TryFastParseInt64(string text, out long result)
    {
        result = 0;
        foreach (var unit in text)
        {
            var digit = unit - '0';
            if (digit < 0 || digit > 9 || (ulong)result > 0x7fffffffffffffff / 10)
                return false;

            result = (result * 10) + digit;
            if (result < 0)
                return false;
        }

        return true;
    }

    private static bool TryParseDecimal(string text, out decimal result)
    {
        if (text.Length <= 19 && TryFastParseInt64(text, out var whole))
        {
            result = whole;
            return true;
        }

        return decimal.TryParse(text, NumberStyles.Number, CultureInfo.InvariantCulture, out result);
    }
}
