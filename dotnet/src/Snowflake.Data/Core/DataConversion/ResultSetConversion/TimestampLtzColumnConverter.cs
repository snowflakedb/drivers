using System.Globalization;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TIMESTAMP_LTZ column.
/// </summary>
/// <remarks>
/// <para>
/// The value is a <see cref="DateTimeOffset"/> holding the instant in <see cref="ConversionOptions.SessionTimeZone"/>,
/// at that time zone's offset for the instant, truncated to 100 ns ticks. Read as <see cref="DateTime"/>, the value
/// is the wall-clock date and time at that offset with <see cref="DateTimeKind.Unspecified"/>. A value whose
/// instant or wall clock is outside the <see cref="DateTime"/> range is a conversion error.
/// </para>
/// <para>
/// Read as <see cref="string"/>, the value is that <see cref="DateTimeOffset"/> in the invariant culture's date,
/// time and offset pattern with exactly scale fractional digits after the seconds, for example
/// <c>01/15/2024 02:30:00.123 -08:00</c> at scale 3, and <see cref="ColumnConverter.GetBytes"/> and
/// <see cref="ColumnConverter.GetChars"/> copy that text. A NULL value read as <see cref="string"/> is null. The
/// other readers are those of <see cref="EpochSecondsColumnConverter"/>.
/// </para>
/// <para>
/// Old-conversions mode returns the previous driver's values for the result shape. For a JSON result the text is
/// the seconds since the epoch, and <see cref="DateTime"/> has <see cref="DateTimeKind.Local"/> when the session time
/// zone is not the machine's local time zone. Before the epoch the value drops the digits below 100 ns toward the
/// epoch, so 1969-12-31 23:59:59.999999999 UTC reads as 1970-01-01 00:00:00 UTC. For an Arrow result the text is the <see cref="DateTimeOffset"/> in
/// the current culture.
/// </para>
/// </remarks>
internal sealed class TimestampLtzColumnConverter :
    EpochSecondsColumnConverter,
    IValueReader<DateTimeOffset>,
    IValueReader<DateTime>,
    IValueReader<string>
{
    private static readonly long EpochTicks = new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc).Ticks;
    private static readonly long MinTicksSinceEpoch = DateTime.MinValue.Ticks - EpochTicks;
    private static readonly long MaxTicksSinceEpoch = DateTime.MaxValue.Ticks - EpochTicks;

    private readonly TimeZoneInfo _sessionTimeZone;

    internal TimestampLtzColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.TIMESTAMP_LTZ), scale, options)
    {
        _sessionTimeZone = options.SessionTimeZone;
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TIMESTAMP_LTZ, scale: 0);

    DateTimeOffset IValueReader<DateTimeOffset>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTimeOffset));
        return Value(row, typeof(DateTimeOffset));
    }

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        var wallClock = Value(row, typeof(DateTime)).DateTime;
        return Mode == ConversionMode.OldJson && !_sessionTimeZone.Equals(TimeZoneInfo.Local)
            ? DateTime.SpecifyKind(wallClock, DateTimeKind.Local)
            : wallClock;
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    protected override string Text(int row) => Mode switch
    {
        ConversionMode.OldJson => Timestamps.SecondsText(row),
        ConversionMode.OldArrow => Value(row, typeof(string)).ToString(CultureInfo.CurrentCulture),
        _ => InvariantText(row),
    };

    protected override object GetNonNullValue(int row) => Value(row, FieldType);

    private string InvariantText(int row)
    {
        var value = Value(row, typeof(string));
        return value.ToString("MM/dd/yyyy HH:mm:ss", CultureInfo.InvariantCulture) + Timestamps.FractionText(row)
            + value.ToString(" zzz", CultureInfo.InvariantCulture);
    }

    private DateTimeOffset Value(int row, Type target)
    {
        var ticks = IsOldJson ? Timestamps.TicksSinceEpochTowardZero(row) : Timestamps.TicksSinceEpoch(row);
        if (ticks is { } sinceEpoch && sinceEpoch >= MinTicksSinceEpoch && sinceEpoch <= MaxTicksSinceEpoch)
        {
            var utc = new DateTimeOffset(EpochTicks + sinceEpoch, TimeSpan.Zero);
            var offset = _sessionTimeZone.GetUtcOffset(utc);
            var wallClockTicks = utc.Ticks + offset.Ticks;
            if (wallClockTicks >= DateTime.MinValue.Ticks && wallClockTicks <= DateTime.MaxValue.Ticks)
                return utc.ToOffset(offset);
        }

        throw ConversionFailed(target);
    }
}
