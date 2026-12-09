using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TIME column.
/// </summary>
/// <remarks>
/// <para>
/// The column arrives as Int32 for scale 0 to 4 and as Int64 for scale 5 to 9, holding the time since midnight
/// in units of 10^-scale seconds. The value is a <see cref="DateTime"/> on 1 January 1970 with
/// <see cref="DateTimeKind.Unspecified"/>, and <see cref="TimeSpan"/> is the time since midnight. Both truncate
/// to 100 ns ticks, so 12:34:56.123456789 reads as 12:34:56.1234567.
/// </para>
/// <para>
/// Read as <see cref="string"/>, the value is the time of day with exactly scale fractional digits, for example
/// <c>12:34:56.123</c> at scale 3 and <c>12:34:56.123456789</c> at scale 9, so the text keeps the digits below
/// 100 ns. <see cref="ColumnConverter.GetBytes"/> and <see cref="ColumnConverter.GetChars"/> copy that text, and
/// <see cref="char"/> is a conversion error because the text is longer than one character. A NULL value read as
/// <see cref="string"/> is null.
/// </para>
/// <para>
/// The numeric and <see cref="bool"/> readers read the seconds since midnight written with exactly scale decimal
/// places, for example <c>45296.123</c> at scale 3. <see cref="decimal"/>, <see cref="double"/> and
/// <see cref="float"/> parse that text. The integer readers need scale 0 and a value that fits the target.
/// <see cref="bool"/> is true when the text starts with <c>1</c>. A NULL value read as any type other than
/// <see cref="string"/> is a conversion error.
/// </para>
/// <para>
/// Old-conversions mode returns the previous driver's values for the result shape. For a JSON result the text is
/// the seconds since midnight, and <see cref="char"/> is its first character. For an Arrow result the text is the
/// <see cref="DateTime"/> in the current culture, and the numeric, <see cref="bool"/> and <see cref="char"/>
/// readers are conversion errors.
/// </para>
/// </remarks>
internal sealed class TimeColumnConverter :
    ColumnConverter,
    IValueReader<DateTime>,
    IValueReader<TimeSpan>,
    IValueReader<string>,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<bool>,
    IValueReader<char>,
    IValueReader<Guid>
{
    private const int MaxScale = 9;
    private const int TickScale = 7;

    private static readonly DateTime Midnight = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);

    private readonly int _scale;
    private readonly long _unitsPerSecond;

    private Int32Array? _int32;
    private Int64Array? _int64;

    internal TimeColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.TIME), options)
    {
        if (scale is < 0 or > MaxScale)
            throw new ArgumentOutOfRangeException(nameof(scale));

        _scale = (int)scale;
        _unitsPerSecond = PowerOfTen(_scale);
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TIME, scale: 0);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        return Value(row);
    }

    TimeSpan IValueReader<TimeSpan>.Read(int row)
    {
        ThrowIfNull(row, typeof(TimeSpan));
        return TimeSpan.FromTicks(Ticks(row));
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    decimal IValueReader<decimal>.Read(int row) =>
        decimal.Parse(SecondsText(row, typeof(decimal)), NumberStyles.Number, CultureInfo.InvariantCulture);

    double IValueReader<double>.Read(int row) =>
        double.Parse(SecondsText(row, typeof(double)), NumberStyles.Float, CultureInfo.InvariantCulture);

    float IValueReader<float>.Read(int row) =>
        float.Parse(SecondsText(row, typeof(float)), NumberStyles.Float, CultureInfo.InvariantCulture);

    long IValueReader<long>.Read(int row) => WholeSeconds(row, typeof(long));

    int IValueReader<int>.Read(int row) => (int)WholeSeconds(row, typeof(int));

    short IValueReader<short>.Read(int row) => (short)WholeSeconds(row, typeof(short), short.MaxValue);

    byte IValueReader<byte>.Read(int row) => (byte)WholeSeconds(row, typeof(byte), byte.MaxValue);

    bool IValueReader<bool>.Read(int row) => SecondsText(row, typeof(bool))[0] == '1';

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        return IsOldArrow ? throw ConversionFailed(typeof(char)) : TextAsChar(row);
    }

    Guid IValueReader<Guid>.Read(int row)
    {
        ThrowIfNull(row, typeof(Guid));
        throw ConversionFailed(typeof(Guid));
    }

    protected override string Text(int row) => Mode switch
    {
        ConversionMode.OldJson => SecondsText(row),
        ConversionMode.OldArrow => Value(row).ToString(CultureInfo.CurrentCulture),
        _ => TimeOfDayText(row),
    };

    protected override void OnUnbind()
    {
        _int32 = null;
        _int64 = null;
    }

    protected override void OnBind(IArrowArray array)
    {
        switch (array)
        {
            case Int32Array int32:
                _int32 = int32;
                break;
            case Int64Array int64:
                _int64 = int64;
                break;
            default:
                throw UnexpectedArrowType(array);
        }
    }

    protected override object GetNonNullValue(int row) => Value(row);

    private static long PowerOfTen(int exponent)
    {
        var result = 1L;
        for (var i = 0; i < exponent; i++)
            result *= 10;
        return result;
    }

    private long Units(int row)
    {
        if (_int32 is not null)
            return _int32.Values[row];
        if (_int64 is not null)
            return _int64.Values[row];

        throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "The TIME column is read before a batch is bound.");
    }

    private long Ticks(int row) => _scale <= TickScale
        ? Units(row) * PowerOfTen(TickScale - _scale)
        : Units(row) / PowerOfTen(_scale - TickScale);

    private DateTime Value(int row) => Midnight.AddTicks(Ticks(row));

    private string SecondsText(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow)
            throw ConversionFailed(target);

        return SecondsText(row);
    }

    private string SecondsText(int row)
    {
        var units = Units(row);
        return WithFraction((units / _unitsPerSecond).ToString(CultureInfo.InvariantCulture), units);
    }

    private string TimeOfDayText(int row)
    {
        var units = Units(row);
        var seconds = units / _unitsPerSecond;
        var time = string.Format(CultureInfo.InvariantCulture, "{0:D2}:{1:D2}:{2:D2}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        return WithFraction(time, units);
    }

    private string WithFraction(string whole, long units)
    {
        if (_scale == 0)
            return whole;

        var fraction = (units % _unitsPerSecond).ToString(CultureInfo.InvariantCulture).PadLeft(_scale, '0');
        return whole + "." + fraction;
    }

    private long WholeSeconds(int row, Type target, long max = long.MaxValue)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow || _scale != 0)
            throw ConversionFailed(target);

        var seconds = Units(row);
        return seconds <= max ? seconds : throw ConversionFailed(target);
    }
}
