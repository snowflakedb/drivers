using System.Globalization;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads a TIMESTAMP_NTZ column.
/// </summary>
/// <remarks>
/// <para>
/// The value is a <see cref="DateTime"/> with <see cref="DateTimeKind.Unspecified"/> holding the wall-clock
/// date and time, truncated to 100 ns ticks, so 2024-01-15 10:30:00.123456789 reads as
/// 2024-01-15 10:30:00.1234567. A value outside the <see cref="DateTime"/> range is a conversion error.
/// </para>
/// <para>
/// Read as <see cref="string"/>, the value is the wall clock in the invariant culture's date and time pattern with
/// exactly scale fractional digits, for example <c>01/15/2024 10:30:00.123</c> at scale 3 and
/// <c>01/15/2024 10:30:00.123456789</c> at scale 9, and <see cref="ColumnConverter.GetBytes"/> and
/// <see cref="ColumnConverter.GetChars"/> copy that text. A NULL value read as <see cref="string"/> is null. The
/// other readers are those of <see cref="EpochSecondsColumnConverter"/>.
/// </para>
/// <para>
/// Old-conversions mode returns the previous driver's values for the result shape. For a JSON result the text is
/// the seconds since the epoch, and before the epoch the <see cref="DateTime"/> drops the digits below 100 ns toward
/// the epoch, so 1969-12-31 23:59:59.123456789 reads as 23:59:59.1234568. For an Arrow result the text is the
/// <see cref="DateTime"/> in the current culture.
/// </para>
/// </remarks>
internal sealed class TimestampNtzColumnConverter :
    EpochSecondsColumnConverter,
    IValueReader<DateTime>,
    IValueReader<string>
{
    private const string InvariantDateTimePattern = "MM/dd/yyyy HH:mm:ss";

    private static readonly DateTime Epoch = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);
    private static readonly long MinTicksSinceEpoch = DateTime.MinValue.Ticks - Epoch.Ticks;
    private static readonly long MaxTicksSinceEpoch = DateTime.MaxValue.Ticks - Epoch.Ticks;

    internal TimestampNtzColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.TIMESTAMP_NTZ), scale, options)
    {
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TIMESTAMP_NTZ, scale: 0);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        return Value(row, typeof(DateTime));
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    protected override string Text(int row) => Mode switch
    {
        ConversionMode.OldJson => Timestamps.SecondsText(row),
        ConversionMode.OldArrow => Value(row, typeof(string)).ToString(CultureInfo.CurrentCulture),
        _ => Value(row, typeof(string)).ToString(InvariantDateTimePattern, CultureInfo.InvariantCulture) + Timestamps.FractionText(row),
    };

    protected override object GetNonNullValue(int row) => Value(row, FieldType);

    private DateTime Value(int row, Type target)
    {
        var ticks = IsOldJson ? Timestamps.TicksSinceEpochTowardZero(row) : Timestamps.TicksSinceEpoch(row);
        if (ticks is not { } sinceEpoch || sinceEpoch < MinTicksSinceEpoch || sinceEpoch > MaxTicksSinceEpoch)
            throw ConversionFailed(target);

        return new DateTime(Epoch.Ticks + sinceEpoch, DateTimeKind.Unspecified);
    }
}
