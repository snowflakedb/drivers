using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TIMESTAMP_TZ column.
/// </summary>
/// <remarks>
/// <para>
/// The column is a struct whose last child is an Int32 <c>timezone</c>: the UTC offset in minutes plus 1440.
/// For scale 0 to 3 the first child is Int64 units of 10^-scale seconds since the Unix epoch. For scale 4 to 9
/// the first children are an Int64 <c>epoch</c> in whole seconds rounded down and an Int32 <c>fraction</c> of
/// nanoseconds.
/// </para>
/// <para>
/// The value is a <see cref="DateTimeOffset"/> at the stored offset, truncated to 100 ns ticks, so
/// 2024-01-15 10:30:00.123456789 +05:30 reads as 2024-01-15 10:30:00.1234567 +05:30. Read as
/// <see cref="DateTime"/>, the value is the wall-clock date and time at that offset with
/// <see cref="DateTimeKind.Unspecified"/>. A value whose instant or wall clock is outside the
/// <see cref="DateTime"/> range is a conversion error.
/// </para>
/// <para>
/// Read as <see cref="string"/>, the value is that <see cref="DateTimeOffset"/> in the invariant culture's date,
/// time and offset pattern with exactly scale fractional digits after the seconds, for example
/// <c>01/15/2024 10:30:00.123 +05:30</c> at scale 3, and <see cref="ColumnConverter.GetBytes"/> and
/// <see cref="ColumnConverter.GetChars"/> copy that text. <see cref="char"/> is a conversion error because the
/// text is longer than one character. A NULL value read as <see cref="string"/> is null.
/// </para>
/// <para>
/// The numeric readers are conversion errors. <see cref="bool"/> reads the text Snowflake sends in a JSON result,
/// the seconds since the epoch and the <c>timezone</c> value separated by a space, for example
/// <c>1705314600.123 1770</c>, and is true when it starts with <c>1</c>. A NULL value read as any type other than
/// <see cref="string"/> is a conversion error.
/// </para>
/// <para>
/// Old-conversions mode returns the previous driver's values for the result shape. For a JSON result the text is
/// the JSON text, <see cref="char"/> is its first character, <see cref="DateTime"/> is a conversion error, and before the epoch the
/// <see cref="DateTimeOffset"/> drops the digits below 100 ns toward the epoch, so
/// 1969-12-31 23:59:59.123456789 +00:00 reads as 23:59:59.1234568 +00:00. For an Arrow result the text is the
/// <see cref="DateTimeOffset"/> in the current culture, and <see cref="bool"/> and <see cref="char"/> are
/// conversion errors.
/// </para>
/// </remarks>
internal sealed class TimestampTzColumnConverter :
    ColumnConverter,
    IValueReader<DateTimeOffset>,
    IValueReader<DateTime>,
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
    private const int MaxCombinedScale = 3;
    private const int TimezoneBias = 1440;

    private static readonly long EpochTicks = new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc).Ticks;
    private static readonly TimeSpan MaxOffset = TimeSpan.FromHours(14);

    private readonly long _scale;
    private readonly EpochTimestampArray _timestamps;
    private Int32Array? _timezones;

    internal TimestampTzColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.TIMESTAMP_TZ), options)
    {
        _scale = scale;
        _timestamps = new EpochTimestampArray(scale);
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TIMESTAMP_TZ, scale: 0);

    DateTimeOffset IValueReader<DateTimeOffset>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTimeOffset));
        return Value(row, typeof(DateTimeOffset));
    }

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        if (IsOldJson)
            throw ConversionFailed(typeof(DateTime));

        return Value(row, typeof(DateTime)).DateTime;
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    decimal IValueReader<decimal>.Read(int row) => throw NotReadableAs(row, typeof(decimal));

    double IValueReader<double>.Read(int row) => throw NotReadableAs(row, typeof(double));

    float IValueReader<float>.Read(int row) => throw NotReadableAs(row, typeof(float));

    long IValueReader<long>.Read(int row) => throw NotReadableAs(row, typeof(long));

    int IValueReader<int>.Read(int row) => throw NotReadableAs(row, typeof(int));

    short IValueReader<short>.Read(int row) => throw NotReadableAs(row, typeof(short));

    byte IValueReader<byte>.Read(int row) => throw NotReadableAs(row, typeof(byte));

    bool IValueReader<bool>.Read(int row) => JsonText(row, typeof(bool))[0] == '1';

    char IValueReader<char>.Read(int row)
    {
        ThrowIfNull(row, typeof(char));
        return IsOldArrow ? throw ConversionFailed(typeof(char)) : TextAsChar(row);
    }

    Guid IValueReader<Guid>.Read(int row) => throw NotReadableAs(row, typeof(Guid));

    protected override string Text(int row) => Mode switch
    {
        ConversionMode.OldJson => JsonText(row),
        ConversionMode.OldArrow => Value(row, typeof(string)).ToString(CultureInfo.CurrentCulture),
        _ => InvariantText(row),
    };

    protected override void OnUnbind()
    {
        _timestamps.Unbind();
        _timezones = null;
    }

    protected override void OnBind(IArrowArray array)
    {
        switch (array)
        {
            case StructArray { Fields.Count: 2 } structArray
                when _scale <= MaxCombinedScale
                    && structArray.Fields[0] is Int64Array units
                    && structArray.Fields[1] is Int32Array timezones:
                _timestamps.BindUnits(units);
                _timezones = timezones;
                break;
            case StructArray { Fields.Count: 3 } structArray
                when _scale > MaxCombinedScale
                    && structArray.Fields[0] is Int64Array epochs
                    && structArray.Fields[1] is Int32Array fractions
                    && structArray.Fields[2] is Int32Array timezones:
                _timestamps.BindEpochs(epochs, fractions);
                _timezones = timezones;
                break;
            default:
                throw UnexpectedArrowType(array);
        }
    }

    protected override object GetNonNullValue(int row) => Value(row, FieldType);

    private DateTimeOffset Value(int row, Type target)
    {
        var offset = Offset(row);
        var ticks = IsOldJson ? _timestamps.TicksSinceEpochTowardZero(row) : _timestamps.TicksSinceEpoch(row);
        if (ticks is not { } sinceEpoch || offset.Duration() > MaxOffset || !IsDateTime(sinceEpoch, offset))
            throw ConversionFailed(target);

        return new DateTimeOffset(EpochTicks + sinceEpoch, TimeSpan.Zero).ToOffset(offset);
    }

    private TimeSpan Offset(int row) => TimeSpan.FromMinutes(_timezones!.Values[row] - TimezoneBias);

    private static bool IsDateTime(long ticksSinceEpoch, TimeSpan offset)
    {
        var minTicks = DateTime.MinValue.Ticks - EpochTicks;
        var maxTicks = DateTime.MaxValue.Ticks - EpochTicks;
        return ticksSinceEpoch >= minTicks
               && ticksSinceEpoch <= maxTicks
               && ticksSinceEpoch + offset.Ticks >= minTicks
               && ticksSinceEpoch + offset.Ticks <= maxTicks;
    }

    private string InvariantText(int row)
    {
        var value = Value(row, typeof(string));
        return value.ToString("MM/dd/yyyy HH:mm:ss", CultureInfo.InvariantCulture) + _timestamps.FractionText(row)
            + value.ToString(" zzz", CultureInfo.InvariantCulture);
    }

    private string JsonText(int row) =>
        _timestamps.SecondsText(row) + " " + _timezones!.Values[row].ToString(CultureInfo.InvariantCulture);

    private string JsonText(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow)
            throw ConversionFailed(target);

        return JsonText(row);
    }

    private Exception NotReadableAs(int row, Type target)
    {
        ThrowIfNull(row, target);
        return ConversionFailed(target);
    }
}
