using System.Globalization;
using Apache.Arrow;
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
/// <see cref="ColumnConverter.GetChars"/> copy that text. <see cref="char"/> is a conversion error because the text is longer than one character. A NULL
/// value read as <see cref="string"/> is null.
/// </para>
/// <para>
/// The numeric and <see cref="bool"/> readers read the signed seconds since the Unix epoch written with exactly
/// scale decimal places, for example <c>1705314600.123</c> at scale 3. <see cref="decimal"/>, <see cref="double"/>
/// and <see cref="float"/> parse that text. The integer readers need scale 0 and a value that fits the target.
/// <see cref="bool"/> is true when the text starts with <c>1</c>. A NULL value read as any type other than
/// <see cref="string"/> is a conversion error.
/// </para>
/// <para>
/// Old-conversions mode returns the previous driver's values for the result shape. For a JSON result the text is
/// the seconds since the epoch, <see cref="char"/> is its first character, and before the epoch the <see cref="DateTime"/> drops the digits below 100 ns toward
/// the epoch, so 1969-12-31 23:59:59.123456789 reads as 23:59:59.1234568. For an Arrow result the text is the <see cref="DateTime"/> in the current culture,
/// and the numeric, <see cref="bool"/> and <see cref="char"/> readers are conversion errors.
/// </para>
/// </remarks>
internal sealed class TimestampNtzColumnConverter :
    ColumnConverter,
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
    private const string InvariantDateTimePattern = "MM/dd/yyyy HH:mm:ss";

    private static readonly DateTime Epoch = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);
    private static readonly long MinTicksSinceEpoch = DateTime.MinValue.Ticks - Epoch.Ticks;
    private static readonly long MaxTicksSinceEpoch = DateTime.MaxValue.Ticks - Epoch.Ticks;

    private readonly long _scale;
    private readonly EpochTimestampArray _timestamps;

    internal TimestampNtzColumnConverter(long scale, ConversionOptions options)
        : base(nameof(SFDataType.TIMESTAMP_NTZ), options)
    {
        _scale = scale;
        _timestamps = new EpochTimestampArray(scale);
    }

    internal override Type FieldType => SnowflakeTypes.CtsType(SFDataType.TIMESTAMP_NTZ, scale: 0);

    DateTime IValueReader<DateTime>.Read(int row)
    {
        ThrowIfNull(row, typeof(DateTime));
        return Value(row, typeof(DateTime));
    }

    string? IValueReader<string>.Read(int row) => TextOrNull(row);

    decimal IValueReader<decimal>.Read(int row) =>
        decimal.Parse(SecondsText(row, typeof(decimal)), NumberStyles.Number, CultureInfo.InvariantCulture);

    double IValueReader<double>.Read(int row) =>
        double.Parse(SecondsText(row, typeof(double)), NumberStyles.Float, CultureInfo.InvariantCulture);

    float IValueReader<float>.Read(int row) =>
        float.Parse(SecondsText(row, typeof(float)), NumberStyles.Float, CultureInfo.InvariantCulture);

    long IValueReader<long>.Read(int row) => WholeSeconds(row, typeof(long), long.MinValue, long.MaxValue);

    int IValueReader<int>.Read(int row) => (int)WholeSeconds(row, typeof(int), int.MinValue, int.MaxValue);

    short IValueReader<short>.Read(int row) =>
        (short)WholeSeconds(row, typeof(short), short.MinValue, short.MaxValue);

    byte IValueReader<byte>.Read(int row) => (byte)WholeSeconds(row, typeof(byte), byte.MinValue, byte.MaxValue);

    bool IValueReader<bool>.Read(int row) => SecondsText(row, typeof(bool))[0] == '1';

    char IValueReader<char>.Read(int row)
    {
        ThrowUnlessSecondsReadable(row, typeof(char));
        return TextAsChar(row);
    }

    Guid IValueReader<Guid>.Read(int row)
    {
        ThrowIfNull(row, typeof(Guid));
        throw ConversionFailed(typeof(Guid));
    }

    protected override string Text(int row) => Mode switch
    {
        ConversionMode.OldJson => _timestamps.SecondsText(row),
        ConversionMode.OldArrow => Value(row, typeof(string)).ToString(CultureInfo.CurrentCulture),
        _ => Value(row, typeof(string)).ToString(InvariantDateTimePattern, CultureInfo.InvariantCulture) + _timestamps.FractionText(row),
    };

    protected override void OnUnbind() => _timestamps.Unbind();

    protected override void OnBind(IArrowArray array)
    {
        if (!_timestamps.TryBind(array))
            throw UnexpectedArrowType(array);
    }

    protected override object GetNonNullValue(int row) => Value(row, FieldType);

    private DateTime Value(int row, Type target)
    {
        var ticks = IsOldJson ? _timestamps.TicksSinceEpochTowardZero(row) : _timestamps.TicksSinceEpoch(row);
        if (ticks is not { } sinceEpoch || sinceEpoch < MinTicksSinceEpoch || sinceEpoch > MaxTicksSinceEpoch)
            throw ConversionFailed(target);

        return new DateTime(Epoch.Ticks + sinceEpoch, DateTimeKind.Unspecified);
    }

    private string SecondsText(int row, Type target)
    {
        ThrowUnlessSecondsReadable(row, target);
        return _timestamps.SecondsText(row);
    }

    private long WholeSeconds(int row, Type target, long min, long max)
    {
        ThrowUnlessSecondsReadable(row, target);
        var seconds = _timestamps.Seconds(row);
        if (_scale != 0 || seconds < min || seconds > max)
            throw ConversionFailed(target);

        return seconds;
    }

    private void ThrowUnlessSecondsReadable(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow)
            throw ConversionFailed(target);
    }
}
