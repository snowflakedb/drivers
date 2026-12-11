using System.Globalization;
using System.Text;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class TimeColumnConverterTest
{
    private static readonly DateTime Midnight = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);

    private static readonly ConversionOptions OldJson = new(true, ResultShape.Json);

    private static readonly ConversionOptions OldArrow = new(true, ResultShape.Arrow);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 45_296L, "12:34:56")]
    [InlineData(1, 452_961L, "12:34:56.1")]
    [InlineData(2, 4_529_612L, "12:34:56.12")]
    [InlineData(3, 45_296_123L, "12:34:56.123")]
    [InlineData(4, 452_961_234L, "12:34:56.1234")]
    [InlineData(5, 4_529_612_345L, "12:34:56.12345")]
    [InlineData(6, 45_296_123_456L, "12:34:56.123456")]
    [InlineData(7, 452_961_234_567L, "12:34:56.1234567")]
    [InlineData(8, 4_529_612_345_678L, "12:34:56.1234567")]
    [InlineData(9, 45_296_123_456_789L, "12:34:56.1234567")]
    public void ValueIsADateTimeOnTheEpochTruncatedToTicks(long scale, long units, string expected)
    {
        var converter = Bound(scale, units);
        var expectedTime = TimeSpan.Parse(expected, CultureInfo.InvariantCulture);

        var value = Assert.IsType<DateTime>(converter.GetValue(0));

        Assert.Equal(Midnight + expectedTime, value);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
        Assert.Equal(value, converter.Get<DateTime>(0));
        Assert.Equal(expectedTime, converter.Get<TimeSpan>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDateTime()
    {
        Assert.Equal(typeof(DateTime), new TimeColumnConverter(9, ConversionOptions.Default).FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(-1)]
    [InlineData(10)]
    public void ScaleOutsideZeroToNineIsRejected(long scale)
    {
        Assert.Throws<ArgumentOutOfRangeException>(() => new TimeColumnConverter(scale, ConversionOptions.Default));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LatestTimeOfDayTruncatesInsteadOfRoundingToTheNextDay()
    {
        var converter = Bound(9, 86_399_999_999_999L);

        Assert.Equal(new DateTime(1970, 1, 1, 23, 59, 59, DateTimeKind.Unspecified).AddTicks(9_999_999), converter.Get<DateTime>(0));
        Assert.Equal(TimeSpan.FromTicks(TimeSpan.TicksPerDay - 1), converter.Get<TimeSpan>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(100L, 1L)]
    [InlineData(50L, 0L)]
    public void NanosecondsBelowATickAreDropped(long nanoseconds, long expectedTicks)
    {
        var converter = Bound(9, nanoseconds);

        Assert.Equal(TimeSpan.FromTicks(expectedTicks), converter.Get<TimeSpan>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 45_296L, "12:34:56")]
    [InlineData(0, 0L, "00:00:00")]
    [InlineData(0, 86_399L, "23:59:59")]
    [InlineData(3, 45_296_123L, "12:34:56.123")]
    [InlineData(3, 45_296_000L, "12:34:56.000")]
    [InlineData(9, 45_296_123_456_789L, "12:34:56.123456789")]
    [InlineData(9, 50L, "00:00:00.000000050")]
    public void StringIsTheTimeOfDayWithTheScaleDigits(long scale, long units, string expected)
    {
        var converter = Bound(scale, units);

        Assert.Equal(expected, converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringIgnoresTheCurrentCulture()
    {
        var converter = Bound(0, 45_296L);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal("12:34:56", converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsCopyTheStringFromTheOffset()
    {
        var converter = Bound(3, 45_296_123L);
        var bytes = new byte[8];
        var chars = new char[8];

        Assert.Equal(12, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(8, converter.GetBytes(0, 3, bytes, 0, 8));
        Assert.Equal("34:56.12", Encoding.UTF8.GetString(bytes));
        Assert.Equal(12, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(8, converter.GetChars(0, 3, chars, 0, 8));
        Assert.Equal("34:56.12", new string(chars));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 45_296L, "45296")]
    [InlineData(3, 45_296_123L, "45296.123")]
    [InlineData(3, 45_296_000L, "45296.000")]
    [InlineData(9, 45_296_000_000_005L, "45296.000000005")]
    [InlineData(9, 123_456_789L, "0.123456789")]
    public void FloatingPointAndDecimalReadTheSecondsSinceMidnight(long scale, long units, string seconds)
    {
        var converter = Bound(scale, units);

        Assert.Equal(decimal.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        Assert.Equal(double.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<double>(0));
        Assert.Equal(float.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<float>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalKeepsTheScaleDigits()
    {
        var converter = Bound(3, 45_296_000L);

        Assert.Equal("45296.000", converter.Get<decimal>(0).ToString(CultureInfo.InvariantCulture));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersReadWholeSecondsAtScaleZero()
    {
        var converter = Bound(0, 45_296L, 255L);

        Assert.Equal(45_296L, converter.Get<long>(0));
        Assert.Equal(45_296, converter.Get<int>(0));
        Assert.Equal((short)255, converter.Get<short>(1));
        Assert.Equal((byte)255, converter.Get<byte>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersThatDoNotFitAreAConversionError()
    {
        var converter = Bound(0, 45_296L, 256L);

        ConversionAssert.Fails(() => converter.Get<short>(0), "TIME", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(1), "TIME", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersAreAConversionErrorWhenTheScaleHasFractionalDigits()
    {
        var converter = Bound(3, 1_000L);

        ConversionAssert.Fails(() => converter.Get<long>(0), "TIME", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIME", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIME", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIME", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanReadsTheFirstCharacterOfTheSeconds()
    {
        var converter = Bound(0, 1L, 45_296L);

        Assert.True(converter.Get<bool>(0));
        Assert.False(converter.Get<bool>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsAConversionErrorBecauseTheTextIsLongerThanOneCharacter()
    {
        var converter = Bound(0, 1L);

        ConversionAssert.Fails(() => converter.Get<char>(0), "TIME", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidIsAConversionError()
    {
        var converter = Bound(0, 45_296L);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIME", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsDbNullStringIsNullAndOtherGettersFail()
    {
        var converter = new TimeColumnConverter(0, ConversionOptions.Default);
        converter.Bind(UnitBatches.Int32((int?)null));

        Assert.Equal(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TIME", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "TIME", typeof(TimeSpan));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "TIME", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<double>(0), "TIME", typeof(double));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "TIME", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TIME", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TIME", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        var converter = Bound(0, 45_296L);

        converter.Unbind();

        Assert.True(converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnotherArrowTypeIsAnInternalError()
    {
        var converter = new TimeColumnConverter(0, ConversionOptions.Default);

        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(UnitBatches.Strings("12:34:56")));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, 45_296L, "45296")]
    [InlineData(3, 45_296_000L, "45296.000")]
    [InlineData(9, 123_456_789L, "0.123456789")]
    public void OldJsonTextIsTheSecondsSinceMidnight(long scale, long units, string seconds)
    {
        var converter = Bound(OldJson, scale, units);

        Assert.Equal(seconds, converter.Get<string>(0));
        Assert.Equal(seconds.Length, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(Encoding.UTF8.GetByteCount(seconds), converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(decimal.Parse(seconds, CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        Assert.Equal(seconds[0], converter.Get<char>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersAreConversionErrorsWhenTheScaleHasFractionalDigits()
    {
        var converter = Bound(OldJson, 3, 45_296_000L);

        ConversionAssert.Fails(() => converter.Get<long>(0), "TIME", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIME", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIME", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIME", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersThatDoNotFitAreConversionErrors()
    {
        var converter = Bound(OldJson, 0, 45_296L);

        Assert.Equal(45_296L, converter.Get<long>(0));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIME", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIME", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextIsTheDateTimeInTheCurrentCulture()
    {
        var converter = Bound(OldArrow, 0, 45_296L);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            Assert.Equal("01.01.1970 12:34:56", converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNumericBooleanAndCharAreConversionErrors()
    {
        var converter = Bound(OldArrow, 0, 45_296L);

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "TIME", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "TIME", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "TIME", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "TIME", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "TIME", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "TIME", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "TIME", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "TIME", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "TIME", typeof(char));
        Assert.Equal(new DateTime(1970, 1, 1, 12, 34, 56, DateTimeKind.Unspecified), converter.Get<DateTime>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldGuidIsAConversionError(bool arrow)
    {
        var converter = Bound(arrow ? OldArrow : OldJson, 0, 45_296L);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "TIME", typeof(Guid));
    }

    private static TimeColumnConverter Bound(long scale, params long[] units) =>
        Bound(ConversionOptions.Default, scale, units);

    private static TimeColumnConverter Bound(ConversionOptions options, long scale, params long[] units)
    {
        var converter = new TimeColumnConverter(scale, options);
        if (scale <= 4)
            converter.Bind(UnitBatches.Int32(units.Select(unit => (int?)checked((int)unit)).ToArray()));
        else
            converter.Bind(UnitBatches.Int64(units.Select(unit => (long?)unit).ToArray()));
        return converter;
    }
}
