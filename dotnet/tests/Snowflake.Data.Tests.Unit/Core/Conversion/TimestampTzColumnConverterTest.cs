using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class TimestampTzColumnConverterTest
{
    private const long January15Seconds = 1_705_314_600L;
    private const int Utc = 1440;
    private const int PlusFiveThirty = 1440 + 330;
    private const int MinusFiveThirty = 1440 - 330;
    private const int MinusEight = 1440 - 480;

    private static readonly ConversionOptions OldJson = new(true, ResultShape.Json);

    private static readonly ConversionOptions OldArrow = new(true, ResultShape.Arrow);

    private static readonly TimeSpan FiveThirty = new(5, 30, 0);

    private static readonly DateTimeOffset January15 = new(2024, 1, 15, 16, 0, 0, FiveThirty);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, 0L)]
    [InlineData(3, 1_705_314_600_123L, 1_230_000L)]
    public void CombinedUnitsValueIsADateTimeOffsetAtTheStoredOffset(long scale, long units, long ticksAfterJanuary15)
    {
        var converter = Bound(scale, (units, PlusFiveThirty));

        var value = Assert.IsType<DateTimeOffset>(converter.GetValue(0));

        Assert.Equal(January15.AddTicks(ticksAfterJanuary15), value);
        Assert.Equal(FiveThirty, value.Offset);
        Assert.Equal(value, converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(4)]
    [InlineData(9)]
    public void EpochStructValueTruncatesNanosecondsToTicks(long scale)
    {
        var converter = BoundEpochs(scale, (January15Seconds, 123_456_789, PlusFiveThirty));

        var value = converter.Get<DateTimeOffset>(0);

        Assert.Equal(January15.AddTicks(1_234_567), value);
        Assert.Equal(FiveThirty, value.Offset);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NegativeOffsetIsKept()
    {
        var converter = Bound(0, (January15Seconds, MinusEight));

        Assert.Equal(new DateTimeOffset(2024, 1, 15, 2, 30, 0, TimeSpan.FromHours(-8)), converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValuesBeforeTheEpochReadTheSameFromBothLayouts()
    {
        var expected = new DateTimeOffset(1969, 12, 31, 23, 59, 59, 500, TimeSpan.Zero);

        Assert.Equal(expected, Bound(3, (-500L, Utc)).Get<DateTimeOffset>(0));
        Assert.Equal(expected, BoundEpochs(9, (-1L, 500_000_000, Utc)).Get<DateTimeOffset>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DigitsBelowATickBeforeTheEpochRoundDown(bool oldArrow)
    {
        var converter = BoundEpochs(oldArrow ? OldArrow : ConversionOptions.Default, 9, (-1L, 999_999_999, PlusFiveThirty));

        var value = converter.Get<DateTimeOffset>(0);

        Assert.Equal(new DateTimeOffset(1970, 1, 1, 5, 29, 59, FiveThirty).AddTicks(9_999_999), value);
        Assert.Equal(FiveThirty, value.Offset);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDropsDigitsBelowATickTowardTheEpoch()
    {
        var converter = BoundEpochs(
            OldJson,
            9,
            (-1L, 999_999_999, PlusFiveThirty),
            (-1L, 500_000_000, Utc),
            (January15Seconds, 123_456_789, PlusFiveThirty));

        var beforeEpoch = converter.Get<DateTimeOffset>(0);
        Assert.Equal(new DateTimeOffset(1970, 1, 1, 5, 30, 0, FiveThirty), beforeEpoch);
        Assert.Equal(FiveThirty, beforeEpoch.Offset);
        Assert.Equal(new DateTimeOffset(1969, 12, 31, 23, 59, 59, 500, TimeSpan.Zero), converter.Get<DateTimeOffset>(1));
        Assert.Equal(January15.AddTicks(1_234_567), converter.Get<DateTimeOffset>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DateTimeIsTheUnspecifiedWallClockAtTheOffset()
    {
        var converter = Bound(0, (January15Seconds, PlusFiveThirty));

        var value = converter.Get<DateTime>(0);

        Assert.Equal(new DateTime(2024, 1, 15, 16, 0, 0, DateTimeKind.Unspecified), value);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueWhoseInstantOrWallClockIsOutsideTheDateTimeRangeIsAConversionError()
    {
        var converter = BoundEpochs(
            9,
            (253_402_300_800L, 0, Utc),
            (253_402_300_799L, 0, PlusFiveThirty),
            (-62_135_596_800L, 0, MinusEight));

        ConversionAssert.Fails(() => converter.Get<DateTimeOffset>(0), "TIMESTAMP_TZ", typeof(DateTimeOffset));
        ConversionAssert.Fails(() => converter.GetValue(0), "TIMESTAMP_TZ", typeof(DateTimeOffset));
        ConversionAssert.Fails(() => converter.Get<string>(0), "TIMESTAMP_TZ", typeof(string));
        ConversionAssert.Fails(() => converter.Get<DateTime>(1), "TIMESTAMP_TZ", typeof(DateTime));
        ConversionAssert.Fails(() => converter.Get<DateTimeOffset>(2), "TIMESTAMP_TZ", typeof(DateTimeOffset));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EarliestAndLatestInstantsAtUtcAreReadable()
    {
        var converter = BoundEpochs(9, (-62_135_596_800L, 0, Utc), (253_402_300_799L, 999_999_999, Utc));

        Assert.Equal(DateTimeOffset.MinValue, converter.Get<DateTimeOffset>(0));
        Assert.Equal(DateTimeOffset.MaxValue, converter.Get<DateTimeOffset>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDateTimeOffset()
    {
        Assert.Equal(typeof(DateTimeOffset), new TimestampTzColumnConverter(9, ConversionOptions.Default).FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, PlusFiveThirty, "01/15/2024 16:00:00 +05:30")]
    [InlineData(3, 1_705_314_600_123L, PlusFiveThirty, "01/15/2024 16:00:00.123 +05:30")]
    [InlineData(3, 1_705_314_600_100L, MinusEight, "01/15/2024 02:30:00.100 -08:00")]
    [InlineData(3, -500L, Utc, "12/31/1969 23:59:59.500 +00:00")]
    public void StringIsTheInvariantDateTimeOffsetWithTheScalesFractionalDigits(long scale, long units, int timezone, string expected)
    {
        var converter = Bound(scale, (units, timezone));
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal(expected, converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(1_705_314_600L, 123_456_789, PlusFiveThirty, "01/15/2024 16:00:00.123456789 +05:30")]
    [InlineData(-1L, 999_999_999, MinusFiveThirty, "12/31/1969 18:29:59.999999999 -05:30")]
    public void StringKeepsTheDigitsBelowATick(long epoch, int fraction, int timezone, string expected)
    {
        Assert.Equal(expected, BoundEpochs(9, (epoch, fraction, timezone)).Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsCopyTheStringFromTheOffset()
    {
        var converter = Bound(0, (January15Seconds, PlusFiveThirty));
        var bytes = new byte[6];
        var chars = new char[6];

        Assert.Equal(26, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(6, converter.GetBytes(0, 20, bytes, 0, 6));
        Assert.Equal("+05:30", Encoding.UTF8.GetString(bytes));
        Assert.Equal(26, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(6, converter.GetChars(0, 20, chars, 0, 6));
        Assert.Equal("+05:30", new string(chars));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NumericReadersAreAConversionError()
    {
        var converter = Bound(0, (0L, Utc));

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIMESTAMP_TZ", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "TIMESTAMP_TZ", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "TIMESTAMP_TZ", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_TZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_TZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_TZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_TZ", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanReadsTheFirstCharacterOfTheJsonText()
    {
        var converter = Bound(0, (January15Seconds, Utc), (-1L, Utc), (0L, Utc));

        Assert.True(converter.Get<bool>(0));
        Assert.False(converter.Get<bool>(1));
        Assert.False(converter.Get<bool>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsAConversionErrorBecauseTheTextIsLongerThanOneCharacter()
    {
        var converter = Bound(0, (0L, Utc));

        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_TZ", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidAndTimeSpanAreAConversionError()
    {
        var converter = Bound(0, (January15Seconds, Utc));

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIMESTAMP_TZ", typeof(Guid));
        ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), "TIMESTAMP_TZ", typeof(TimeSpan));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(3)]
    [InlineData(9)]
    public void NullIsDbNullStringIsNullAndOtherGettersFail(long scale)
    {
        var converter = new TimestampTzColumnConverter(scale, ConversionOptions.Default);
        IArrowArray array = scale <= 3 ? UnitBatches.TimestampTzUnits([null]) : UnitBatches.TimestampTzEpochs([null]);
        converter.Bind(array);

        Assert.Equal(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => converter.Get<DateTimeOffset>(0), "TIMESTAMP_TZ", typeof(DateTimeOffset));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TIMESTAMP_TZ", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "TIMESTAMP_TZ", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "TIMESTAMP_TZ", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TIMESTAMP_TZ", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TIMESTAMP_TZ", typeof(char));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TIMESTAMP_TZ", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        var converter = Bound(0, (January15Seconds, Utc));

        converter.Unbind();

        Assert.True(converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingALayoutThatDoesNotMatchTheScaleIsAnInternalError()
    {
        var combined = new TimestampTzColumnConverter(3, ConversionOptions.Default);
        var epochs = new TimestampTzColumnConverter(9, ConversionOptions.Default);

        AssertInternalError(() => combined.Bind(UnitBatches.TimestampTzEpochs((January15Seconds, 0, Utc))));
        AssertInternalError(() => epochs.Bind(UnitBatches.TimestampTzUnits((January15Seconds, Utc))));
        AssertInternalError(() => combined.Bind(UnitBatches.Int64(January15Seconds)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(PlusFiveThirty, 330)]
    [InlineData(MinusFiveThirty, -330)]
    [InlineData(MinusEight, -480)]
    public void OldJsonValueKeepsTheMinutesOfTheOffset(int timezone, int minutes)
    {
        var converter = Bound(OldJson, 0, (January15Seconds, timezone));

        var value = Assert.IsType<DateTimeOffset>(converter.GetValue(0));

        Assert.Equal(TimeSpan.FromMinutes(minutes), value.Offset);
        Assert.Equal(January15.UtcDateTime, value.UtcDateTime);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, PlusFiveThirty, "1705314600 1770")]
    [InlineData(3, 1_705_314_600_123L, PlusFiveThirty, "1705314600.123 1770")]
    [InlineData(3, -1_250L, Utc, "-1.250 1440")]
    public void OldJsonTextIsTheSecondsAndTheTimezone(long scale, long units, int timezone, string text)
    {
        var converter = Bound(OldJson, scale, (units, timezone));

        Assert.Equal(text, converter.Get<string>(0));
        Assert.Equal(text.Length, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(Encoding.UTF8.GetByteCount(text), converter.GetBytes(0, 0, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonTextOfTheEpochStructHasEveryNanosecond()
    {
        var converter = BoundEpochs(OldJson, 9, (January15Seconds, 5, PlusFiveThirty));

        Assert.Equal("1705314600.000000005 1770", converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDateTimeIsAConversionError()
    {
        var converter = Bound(OldJson, 0, (January15Seconds, Utc));

        ConversionAssert.Fails(() => converter.Get<DateTime>(0), "TIMESTAMP_TZ", typeof(DateTime));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonNumericReadersFailToParseTheText()
    {
        var converter = Bound(OldJson, 3, (1_705_314_600_123L, PlusFiveThirty), (12_000L, Utc));

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIMESTAMP_TZ", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "TIMESTAMP_TZ", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "TIMESTAMP_TZ", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_TZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_TZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_TZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_TZ", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<int>(1), "TIMESTAMP_TZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<byte>(1), "TIMESTAMP_TZ", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonBooleanAndCharReadTheFirstCharacterOfTheText()
    {
        var converter = Bound(OldJson, 0, (January15Seconds, Utc), (-1L, Utc));

        Assert.True(converter.Get<bool>(0));
        Assert.False(converter.Get<bool>(1));
        Assert.Equal('1', converter.Get<char>(0));
        Assert.Equal('-', converter.Get<char>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextIsTheDateTimeOffsetInTheCurrentCulture()
    {
        var converter = Bound(OldArrow, 3, (1_705_314_600_123L, PlusFiveThirty));
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal("15.01.2024 16:00:00 +05:30", converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowKeepsTheMinutesOfTheOffsetAndReadsTheWallClock()
    {
        var converter = Bound(OldArrow, 0, (January15Seconds, PlusFiveThirty));

        Assert.Equal(FiveThirty, converter.Get<DateTimeOffset>(0).Offset);
        Assert.Equal(new DateTime(2024, 1, 15, 16, 0, 0, DateTimeKind.Unspecified), converter.Get<DateTime>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNumericBooleanAndCharAreConversionErrors()
    {
        var converter = Bound(OldArrow, 0, (January15Seconds, Utc));

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIMESTAMP_TZ", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "TIMESTAMP_TZ", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "TIMESTAMP_TZ", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_TZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_TZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_TZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_TZ", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "TIMESTAMP_TZ", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_TZ", typeof(char));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldGuidIsAConversionError(bool arrow)
    {
        var converter = Bound(arrow ? OldArrow : OldJson, 0, (January15Seconds, Utc));

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIMESTAMP_TZ", typeof(Guid));
    }

    private static void AssertInternalError(Action bind)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(bind);

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static TimestampTzColumnConverter Bound(long scale, params (long Units, int Timezone)?[] values) =>
        Bound(ConversionOptions.Default, scale, values);

    private static TimestampTzColumnConverter Bound(
        ConversionOptions options, long scale, params (long Units, int Timezone)?[] values)
    {
        var converter = new TimestampTzColumnConverter(scale, options);
        converter.Bind(UnitBatches.TimestampTzUnits(values));
        return converter;
    }

    private static TimestampTzColumnConverter BoundEpochs(
        long scale, params (long Epoch, int Fraction, int Timezone)?[] values) =>
        BoundEpochs(ConversionOptions.Default, scale, values);

    private static TimestampTzColumnConverter BoundEpochs(
        ConversionOptions options, long scale, params (long Epoch, int Fraction, int Timezone)?[] values)
    {
        var converter = new TimestampTzColumnConverter(scale, options);
        converter.Bind(UnitBatches.TimestampTzEpochs(values));
        return converter;
    }
}
