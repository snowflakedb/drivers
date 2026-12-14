using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;
using TimeZoneConverter;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class TimestampLtzColumnConverterTest
{
    private const long January15Seconds = 1_705_314_600L;
    private const long July1Seconds = 1_719_835_200L;

    private static readonly TimeZoneInfo LosAngeles = TZConvert.GetTimeZoneInfo("America/Los_Angeles");

    private static readonly ConversionOptions InLosAngeles = ConversionOptions.Default with { SessionTimeZone = LosAngeles };

    private static readonly ConversionOptions OldJson = new(true, ResultShape.Json) { SessionTimeZone = LosAngeles };

    private static readonly ConversionOptions OldArrow = new(true, ResultShape.Arrow) { SessionTimeZone = LosAngeles };

    private static readonly DateTimeOffset January15 = new(2024, 1, 15, 2, 30, 0, TimeSpan.FromHours(-8));

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, 0L)]
    [InlineData(3, 1_705_314_600_123L, 1_230_000L)]
    [InlineData(7, 17_053_146_001_234_567L, 1_234_567L)]
    public void Int64ValueIsTheInstantInTheSessionTimeZone(long scale, long units, long ticksAfterJanuary15)
    {
        var converter = Bound(InLosAngeles, scale, units);

        var value = Assert.IsType<DateTimeOffset>(converter.GetValue(0));

        Assert.Equal(January15.AddTicks(ticksAfterJanuary15), value);
        Assert.Equal(TimeSpan.FromHours(-8), value.Offset);
        Assert.Equal(value, converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(8)]
    [InlineData(9)]
    public void StructValueTruncatesNanosecondsToTicks(long scale)
    {
        var converter = BoundStruct(InLosAngeles, scale, (January15Seconds, 123_456_789));

        Assert.Equal(January15.AddTicks(1_234_567), converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OffsetFollowsDaylightSavingTime()
    {
        var converter = Bound(InLosAngeles, 0, July1Seconds);

        var value = converter.Get<DateTimeOffset>(0);

        Assert.Equal(new DateTimeOffset(2024, 7, 1, 5, 0, 0, TimeSpan.FromHours(-7)), value);
        Assert.Equal(TimeSpan.FromHours(-7), value.Offset);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OffsetInTheRepeatedHourIsTheOffsetOfTheInstant(bool oldJson)
    {
        var daylight = DateTimeOffset.Parse("2024-11-03 08:30:00 +00:00", CultureInfo.InvariantCulture);
        var standard = daylight.AddHours(1);
        var converter = Bound(oldJson ? OldJson : InLosAngeles, 0, daylight.ToUnixTimeSeconds(), standard.ToUnixTimeSeconds());

        var first = converter.Get<DateTimeOffset>(0);
        var second = converter.Get<DateTimeOffset>(1);

        Assert.Equal(new DateTimeOffset(2024, 11, 3, 1, 30, 0, TimeSpan.FromHours(-7)), first);
        Assert.Equal(TimeSpan.FromHours(-7), first.Offset);
        Assert.Equal(new DateTimeOffset(2024, 11, 3, 1, 30, 0, TimeSpan.FromHours(-8)), second);
        Assert.Equal(TimeSpan.FromHours(-8), second.Offset);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultSessionTimeZoneIsTheLocalTimeZone()
    {
        var converter = Bound(ConversionOptions.Default, 0, January15Seconds);
        var instant = DateTimeOffset.FromUnixTimeSeconds(January15Seconds);

        var value = converter.Get<DateTimeOffset>(0);

        Assert.Equal(instant, value);
        Assert.Equal(TimeZoneInfo.Local.GetUtcOffset(instant), value.Offset);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValuesBeforeTheEpochReadTheSameFromBothLayouts()
    {
        var expected = new DateTimeOffset(1969, 12, 31, 15, 59, 59, 500, TimeSpan.FromHours(-8));

        Assert.Equal(expected, Bound(InLosAngeles, 3, -500L).Get<DateTimeOffset>(0));
        Assert.Equal(expected, BoundStruct(InLosAngeles, 9, (-1L, 500_000_000)).Get<DateTimeOffset>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DigitsBelowATickBeforeTheEpochRoundDown(bool oldArrow)
    {
        var converter = BoundStruct(oldArrow ? OldArrow : InLosAngeles, 9, (-1L, 999_999_999));

        var expected = new DateTimeOffset(1969, 12, 31, 15, 59, 59, TimeSpan.FromHours(-8)).AddTicks(9_999_999);
        Assert.Equal(expected, converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDropsDigitsBelowATickTowardTheEpoch()
    {
        var converter = BoundStruct(OldJson, 9, (-1L, 999_999_999), (-1L, 500_000_000), (January15Seconds, 123_456_789));

        Assert.Equal(new DateTimeOffset(1969, 12, 31, 16, 0, 0, TimeSpan.FromHours(-8)), converter.Get<DateTimeOffset>(0));
        Assert.Equal(new DateTimeOffset(1969, 12, 31, 15, 59, 59, 500, TimeSpan.FromHours(-8)), converter.Get<DateTimeOffset>(1));
        Assert.Equal(January15.AddTicks(1_234_567), converter.Get<DateTimeOffset>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DateTimeIsTheUnspecifiedWallClockInTheSessionTimeZone()
    {
        var converter = Bound(InLosAngeles, 0, January15Seconds);

        var value = converter.Get<DateTime>(0);

        Assert.Equal(new DateTime(2024, 1, 15, 2, 30, 0, DateTimeKind.Unspecified), value);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueWhoseInstantOrWallClockIsOutsideTheDateTimeRangeIsAConversionError()
    {
        var converter = BoundStruct(InLosAngeles, 9, (253_402_300_800L, 0), (-62_135_596_800L, 0));

        ConversionAssert.Fails(() => converter.Get<DateTimeOffset>(0), "TIMESTAMP_LTZ", typeof(DateTimeOffset));
        ConversionAssert.Fails(() => converter.GetValue(0), "TIMESTAMP_LTZ", typeof(DateTimeOffset));
        ConversionAssert.Fails(() => converter.Get<string>(0), "TIMESTAMP_LTZ", typeof(string));
        ConversionAssert.Fails(() => converter.Get<DateTime>(1), "TIMESTAMP_LTZ", typeof(DateTime));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EarliestAndLatestInstantsInUtcAreReadable()
    {
        var options = ConversionOptions.Default with { SessionTimeZone = TimeZoneInfo.Utc };
        var converter = BoundStruct(options, 9, (-62_135_596_800L, 0), (253_402_300_799L, 999_999_999));

        Assert.Equal(DateTimeOffset.MinValue, converter.Get<DateTimeOffset>(0));
        Assert.Equal(DateTimeOffset.MaxValue, converter.Get<DateTimeOffset>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDateTimeOffset()
    {
        Assert.Equal(typeof(DateTimeOffset), new TimestampLtzColumnConverter(9, ConversionOptions.Default).FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, "01/15/2024 02:30:00 -08:00")]
    [InlineData(3, 1_705_314_600_123L, "01/15/2024 02:30:00.123 -08:00")]
    [InlineData(3, 1_705_314_600_100L, "01/15/2024 02:30:00.100 -08:00")]
    [InlineData(3, -500L, "12/31/1969 15:59:59.500 -08:00")]
    public void StringIsTheInvariantDateTimeOffsetWithTheScalesFractionalDigits(long scale, long units, string expected)
    {
        var converter = Bound(InLosAngeles, scale, units);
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
    [InlineData(1_705_314_600L, 123_456_789, "01/15/2024 02:30:00.123456789 -08:00")]
    [InlineData(-1L, 999_999_999, "12/31/1969 15:59:59.999999999 -08:00")]
    public void StringKeepsTheDigitsBelowATick(long epoch, int fraction, string expected)
    {
        Assert.Equal(expected, BoundStruct(InLosAngeles, 9, (epoch, fraction)).Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsCopyTheStringFromTheOffset()
    {
        var converter = Bound(InLosAngeles, 0, January15Seconds);
        var bytes = new byte[6];
        var chars = new char[6];

        Assert.Equal(26, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(6, converter.GetBytes(0, 20, bytes, 0, 6));
        Assert.Equal("-08:00", Encoding.UTF8.GetString(bytes));
        Assert.Equal(26, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(6, converter.GetChars(0, 20, chars, 0, 6));
        Assert.Equal("-08:00", new string(chars));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, "1705314600")]
    [InlineData(3, 1_705_314_600_123L, "1705314600.123")]
    [InlineData(3, -500L, "-0.500")]
    public void FloatingPointAndDecimalReadTheSecondsSinceTheEpoch(long scale, long units, string seconds)
    {
        var converter = Bound(InLosAngeles, scale, units);

        Assert.Equal(decimal.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        Assert.Equal(double.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<double>(0));
        Assert.Equal(float.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<float>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersReadWholeSecondsAtScaleZero()
    {
        var converter = Bound(InLosAngeles, 0, January15Seconds, 255L);

        Assert.Equal(January15Seconds, converter.Get<long>(0));
        Assert.Equal((int)January15Seconds, converter.Get<int>(0));
        Assert.Equal((short)255, converter.Get<short>(1));
        Assert.Equal((byte)255, converter.Get<byte>(1));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_LTZ", typeof(short));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanReadsTheFirstCharacterOfTheSeconds()
    {
        var converter = Bound(InLosAngeles, 0, 1L, -1L);

        Assert.True(converter.Get<bool>(0));
        Assert.False(converter.Get<bool>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsAConversionErrorBecauseTheTextIsLongerThanOneCharacter()
    {
        var converter = Bound(InLosAngeles, 0, 1L);

        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_LTZ", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonCharIsTheFirstCharacterOfTheSeconds()
    {
        var converter = Bound(OldJson, 0, 1L, -1L);

        Assert.Equal('1', converter.Get<char>(0));
        Assert.Equal('-', converter.Get<char>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidAndTimeSpanAreAConversionError()
    {
        var converter = Bound(InLosAngeles, 0, January15Seconds);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIMESTAMP_LTZ", typeof(Guid));
        ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), "TIMESTAMP_LTZ", typeof(TimeSpan));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void NullIsDbNullStringIsNullAndOtherGettersFail(bool structLayout)
    {
        var converter = new TimestampLtzColumnConverter(9, InLosAngeles);
        IArrowArray array = structLayout ? UnitBatches.EpochFractions([null]) : UnitBatches.Int64((long?)null);
        converter.Bind(array);

        Assert.Equal(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => converter.Get<DateTimeOffset>(0), "TIMESTAMP_LTZ", typeof(DateTimeOffset));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TIMESTAMP_LTZ", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "TIMESTAMP_LTZ", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "TIMESTAMP_LTZ", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TIMESTAMP_LTZ", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TIMESTAMP_LTZ", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnotherArrowTypeIsAnInternalError()
    {
        var converter = new TimestampLtzColumnConverter(0, InLosAngeles);

        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(UnitBatches.Strings("1705314600")));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, "1705314600")]
    [InlineData(3, 1_705_314_600_123L, "1705314600.123")]
    [InlineData(3, -500L, "-0.500")]
    public void OldJsonTextIsTheSecondsSinceTheEpoch(long scale, long units, string seconds)
    {
        var converter = Bound(OldJson, scale, units);

        Assert.Equal(seconds, converter.Get<string>(0));
        Assert.Equal(seconds.Length, converter.GetChars(0, 0, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDateTimeIsLocalWhenTheSessionTimeZoneIsNotTheMachines()
    {
        var other = NotTheLocalTimeZone();
        var converter = Bound(OldJson with { SessionTimeZone = other }, 0, January15Seconds);
        var instant = DateTimeOffset.FromUnixTimeSeconds(January15Seconds);

        var value = converter.Get<DateTime>(0);

        Assert.Equal(TimeZoneInfo.ConvertTime(instant, other).DateTime, value);
        Assert.Equal(DateTimeKind.Local, value.Kind);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDateTimeIsUnspecifiedInTheLocalTimeZone()
    {
        var converter = Bound(OldJson with { SessionTimeZone = TimeZoneInfo.Local }, 0, January15Seconds);

        Assert.Equal(DateTimeKind.Unspecified, converter.Get<DateTime>(0).Kind);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersScanTheSeconds()
    {
        var converter = Bound(OldJson, 3, 1_705_314_600_123L);

        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_LTZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_LTZ", typeof(int));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextIsTheDateTimeOffsetInTheCurrentCulture()
    {
        var converter = Bound(OldArrow, 3, 1_705_314_600_123L);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal("15.01.2024 02:30:00 -08:00", converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNumericBooleanAndCharAreConversionErrors()
    {
        var converter = Bound(OldArrow, 0, January15Seconds);

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIMESTAMP_LTZ", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_LTZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "TIMESTAMP_LTZ", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_LTZ", typeof(char));
        Assert.Equal(new DateTime(2024, 1, 15, 2, 30, 0, DateTimeKind.Unspecified), converter.Get<DateTime>(0));
    }

    private static TimeZoneInfo NotTheLocalTimeZone()
    {
        var tokyo = TZConvert.GetTimeZoneInfo("Asia/Tokyo");
        return LosAngeles.Equals(TimeZoneInfo.Local) ? tokyo : LosAngeles;
    }

    private static TimestampLtzColumnConverter Bound(ConversionOptions options, long scale, params long[] units)
    {
        var converter = new TimestampLtzColumnConverter(scale, options);
        converter.Bind(UnitBatches.Int64(units.Select(unit => (long?)unit).ToArray()));
        return converter;
    }

    private static TimestampLtzColumnConverter BoundStruct(
        ConversionOptions options, long scale, params (long Epoch, int Fraction)?[] values)
    {
        var converter = new TimestampLtzColumnConverter(scale, options);
        converter.Bind(UnitBatches.EpochFractions(values));
        return converter;
    }
}
