using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class TimestampNtzColumnConverterTest
{
    private const long January15Seconds = 1_705_314_600L;

    private static readonly ConversionOptions OldJson = new(true, ResultShape.Json);

    private static readonly ConversionOptions OldArrow = new(true, ResultShape.Arrow);

    private static readonly DateTime January15 = new(2024, 1, 15, 10, 30, 0, DateTimeKind.Unspecified);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, 0L)]
    [InlineData(3, 1_705_314_600_123L, 1_230_000L)]
    [InlineData(6, 1_705_314_600_123_456L, 1_234_560L)]
    [InlineData(7, 17_053_146_001_234_567L, 1_234_567L)]
    public void Int64ValueIsAnUnspecifiedDateTime(long scale, long units, long ticksAfterJanuary15)
    {
        var converter = Bound(scale, units);

        var value = Assert.IsType<DateTime>(converter.GetValue(0));

        Assert.Equal(January15.AddTicks(ticksAfterJanuary15), value);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
        Assert.Equal(value, converter.Get<DateTime>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(8)]
    [InlineData(9)]
    public void StructValueTruncatesNanosecondsToTicks(long scale)
    {
        var converter = BoundStruct(scale, (January15Seconds, 123_456_789));

        Assert.Equal(January15.AddTicks(1_234_567), converter.Get<DateTime>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValuesBeforeTheEpochReadTheSameFromBothLayouts()
    {
        var expected = new DateTime(1969, 12, 31, 23, 59, 59, 500, DateTimeKind.Unspecified);

        Assert.Equal(expected, Bound(3, -500L).Get<DateTime>(0));
        Assert.Equal(expected, BoundStruct(9, (-1L, 500_000_000)).Get<DateTime>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DigitsBelowATickBeforeTheEpochRoundDown()
    {
        var expected = new DateTime(1969, 12, 31, 23, 59, 59, DateTimeKind.Unspecified).AddTicks(1_234_567);

        Assert.Equal(expected, BoundStruct(9, (-1L, 123_456_789)).Get<DateTime>(0));
        Assert.Equal(expected, BoundStruct(OldArrow, 9, (-1L, 123_456_789)).Get<DateTime>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDropsDigitsBelowATickTowardTheEpoch()
    {
        var converter = BoundStruct(OldJson, 9, (-1L, 123_456_789), (-1L, 500_000_000), (January15Seconds, 123_456_789));

        Assert.Equal(new DateTime(1969, 12, 31, 23, 59, 59, DateTimeKind.Unspecified).AddTicks(1_234_568), converter.Get<DateTime>(0));
        Assert.Equal(new DateTime(1969, 12, 31, 23, 59, 59, 500, DateTimeKind.Unspecified), converter.Get<DateTime>(1));
        Assert.Equal(January15.AddTicks(1_234_567), converter.Get<DateTime>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EarliestAndLatestDateTimesAreReadable()
    {
        var converter = BoundStruct(9, (-62_135_596_800L, 0), (253_402_300_799L, 999_999_999));

        Assert.Equal(DateTime.MinValue, converter.Get<DateTime>(0));
        Assert.Equal(DateTime.MaxValue, converter.Get<DateTime>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueOutsideTheDateTimeRangeIsAConversionError()
    {
        var converter = BoundStruct(9, (253_402_300_800L, 0), (long.MaxValue, 0));

        ConversionAssert.Fails(() => converter.Get<DateTime>(0), "TIMESTAMP_NTZ", typeof(DateTime));
        ConversionAssert.Fails(() => converter.GetValue(0), "TIMESTAMP_NTZ", typeof(DateTime));
        ConversionAssert.Fails(() => converter.Get<string>(0), "TIMESTAMP_NTZ", typeof(string));
        ConversionAssert.Fails(() => converter.Get<DateTime>(1), "TIMESTAMP_NTZ", typeof(DateTime));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDateTime()
    {
        Assert.Equal(typeof(DateTime), new TimestampNtzColumnConverter(9, ConversionOptions.Default).FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(-1)]
    [InlineData(10)]
    public void ScaleOutsideZeroToNineIsRejected(long scale)
    {
        Assert.Throws<ArgumentOutOfRangeException>(() => new TimestampNtzColumnConverter(scale, ConversionOptions.Default));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, "01/15/2024 10:30:00")]
    [InlineData(3, 1_705_314_600_123L, "01/15/2024 10:30:00.123")]
    [InlineData(3, 1_705_314_600_000L, "01/15/2024 10:30:00.000")]
    [InlineData(7, 17_053_146_001_234_567L, "01/15/2024 10:30:00.1234567")]
    [InlineData(3, -500L, "12/31/1969 23:59:59.500")]
    public void StringIsTheInvariantDateTimeWithTheScalesFractionalDigits(long scale, long units, string expected)
    {
        var converter = Bound(scale, units);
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
    [InlineData(1_705_314_600L, 123_456_789, "01/15/2024 10:30:00.123456789")]
    [InlineData(-1L, 999_999_999, "12/31/1969 23:59:59.999999999")]
    public void StringKeepsTheDigitsBelowATick(long epoch, int fraction, string expected)
    {
        Assert.Equal(expected, BoundStruct(9, (epoch, fraction)).Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsCopyTheStringFromTheOffset()
    {
        var converter = Bound(0, January15Seconds);
        var bytes = new byte[8];
        var chars = new char[8];

        Assert.Equal(19, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(8, converter.GetBytes(0, 11, bytes, 0, 8));
        Assert.Equal("10:30:00", Encoding.UTF8.GetString(bytes));
        Assert.Equal(19, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(8, converter.GetChars(0, 11, chars, 0, 8));
        Assert.Equal("10:30:00", new string(chars));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 1_705_314_600L, "1705314600")]
    [InlineData(3, 1_705_314_600_123L, "1705314600.123")]
    [InlineData(3, 1_705_314_600_000L, "1705314600.000")]
    [InlineData(3, -500L, "-0.500")]
    [InlineData(3, -1_500L, "-1.500")]
    [InlineData(3, -2_000L, "-2.000")]
    public void FloatingPointAndDecimalReadTheSecondsSinceTheEpoch(long scale, long units, string seconds)
    {
        var converter = Bound(scale, units);

        Assert.Equal(decimal.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        Assert.Equal(double.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<double>(0));
        Assert.Equal(float.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<float>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalReadsEveryNanosecondOfTheStructLayout()
    {
        var converter = BoundStruct(9, (January15Seconds, 5), (-1L, 999_999_999));

        Assert.Equal("1705314600.000000005", converter.Get<decimal>(0).ToString(CultureInfo.InvariantCulture));
        Assert.Equal("-0.000000001", converter.Get<decimal>(1).ToString(CultureInfo.InvariantCulture));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersReadWholeSecondsAtScaleZero()
    {
        var converter = Bound(0, January15Seconds, 255L, -1L);

        Assert.Equal(January15Seconds, converter.Get<long>(0));
        Assert.Equal((int)January15Seconds, converter.Get<int>(0));
        Assert.Equal((short)255, converter.Get<short>(1));
        Assert.Equal((byte)255, converter.Get<byte>(1));
        Assert.Equal(-1L, converter.Get<long>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersThatDoNotFitAreAConversionError()
    {
        var converter = Bound(0, January15Seconds, 3_000_000_000L, -1L);

        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_NTZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<int>(1), "TIMESTAMP_NTZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<byte>(2), "TIMESTAMP_NTZ", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersAreAConversionErrorWhenTheScaleHasFractionalDigits()
    {
        var converter = Bound(3, 1_000L);

        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_NTZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_NTZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_NTZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_NTZ", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanReadsTheFirstCharacterOfTheSeconds()
    {
        var converter = Bound(0, 1L, January15Seconds, -1L);

        Assert.True(converter.Get<bool>(0));
        Assert.True(converter.Get<bool>(1));
        Assert.False(converter.Get<bool>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsAConversionErrorBecauseTheTextIsLongerThanOneCharacter()
    {
        var converter = Bound(0, 1L);

        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_NTZ", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonCharIsTheFirstCharacterOfTheSeconds()
    {
        var converter = Bound(OldJson, 0, 1L, -1L);

        Assert.Equal('1', converter.Get<char>(0));
        Assert.Equal('-', converter.Get<char>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidIsAConversionError()
    {
        var converter = Bound(0, January15Seconds);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIMESTAMP_NTZ", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimeSpanIsAConversionError()
    {
        var converter = Bound(0, January15Seconds);

        ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), "TIMESTAMP_NTZ", typeof(TimeSpan));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void NullIsDbNullStringIsNullAndOtherGettersFail(bool structLayout)
    {
        var converter = new TimestampNtzColumnConverter(9, ConversionOptions.Default);
        IArrowArray array = structLayout ? UnitBatches.EpochFractions([null]) : UnitBatches.Int64((long?)null);
        converter.Bind(array);

        Assert.Equal(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TIMESTAMP_NTZ", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "TIMESTAMP_NTZ", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<double>(0), "TIMESTAMP_NTZ", typeof(double));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "TIMESTAMP_NTZ", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TIMESTAMP_NTZ", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TIMESTAMP_NTZ", typeof(char));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TIMESTAMP_NTZ", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        var converter = Bound(0, January15Seconds);

        converter.Unbind();

        Assert.True(converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnotherArrowTypeIsAnInternalError()
    {
        var converter = new TimestampNtzColumnConverter(0, ConversionOptions.Default);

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
        Assert.Equal(Encoding.UTF8.GetByteCount(seconds), converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(decimal.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<decimal>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonTextOutsideTheDateTimeRangeIsStillReadable()
    {
        var converter = BoundStruct(OldJson, 9, (253_402_300_800L, 0));

        Assert.Equal("253402300800.000000000", converter.Get<string>(0));
        ConversionAssert.Fails(() => converter.Get<DateTime>(0), "TIMESTAMP_NTZ", typeof(DateTime));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersAreConversionErrorsWhenTheScaleHasFractionalDigits()
    {
        var converter = Bound(OldJson, 3, 1_705_314_600_123L, 12_500L);

        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_NTZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_NTZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_NTZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_NTZ", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<int>(1), "TIMESTAMP_NTZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(1), "TIMESTAMP_NTZ", typeof(short));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersThatDoNotFitAreConversionErrors()
    {
        var converter = Bound(OldJson, 0, January15Seconds, 3_000_000_000L);

        Assert.Equal(January15Seconds, converter.Get<long>(0));
        Assert.Equal((int)January15Seconds, converter.Get<int>(0));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_NTZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_NTZ", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<int>(1), "TIMESTAMP_NTZ", typeof(int));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextIsTheDateTimeInTheCurrentCulture()
    {
        var converter = Bound(OldArrow, 3, 1_705_314_600_123L);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal("15.01.2024 10:30:00", converter.Get<string>(0));
            Assert.Equal(19, converter.GetBytes(0, 0, null, 0, 0));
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

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIMESTAMP_NTZ", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "TIMESTAMP_NTZ", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "TIMESTAMP_NTZ", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIMESTAMP_NTZ", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIMESTAMP_NTZ", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIMESTAMP_NTZ", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIMESTAMP_NTZ", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "TIMESTAMP_NTZ", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "TIMESTAMP_NTZ", typeof(char));
        Assert.Equal(January15, converter.Get<DateTime>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldGuidIsAConversionError(bool arrow)
    {
        var converter = Bound(arrow ? OldArrow : OldJson, 0, January15Seconds);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIMESTAMP_NTZ", typeof(Guid));
    }

    private static TimestampNtzColumnConverter Bound(long scale, params long[] units) =>
        Bound(ConversionOptions.Default, scale, units);

    private static TimestampNtzColumnConverter Bound(ConversionOptions options, long scale, params long[] units)
    {
        var converter = new TimestampNtzColumnConverter(scale, options);
        converter.Bind(UnitBatches.Int64(units.Select(unit => (long?)unit).ToArray()));
        return converter;
    }

    private static TimestampNtzColumnConverter BoundStruct(long scale, params (long Epoch, int Fraction)?[] values) =>
        BoundStruct(ConversionOptions.Default, scale, values);

    private static TimestampNtzColumnConverter BoundStruct(
        ConversionOptions options, long scale, params (long Epoch, int Fraction)?[] values)
    {
        var converter = new TimestampNtzColumnConverter(scale, options);
        converter.Bind(UnitBatches.EpochFractions(values));
        return converter;
    }
}
