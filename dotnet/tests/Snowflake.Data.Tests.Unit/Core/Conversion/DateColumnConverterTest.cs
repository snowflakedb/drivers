using System.Globalization;
using System.Text;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class DateColumnConverterTest
{
    private static readonly ConversionOptions OldJson = new(true, ResultShape.Json);

    private static readonly ConversionOptions OldArrow = new(true, ResultShape.Arrow);

    private readonly DateColumnConverter _converter = new(ConversionOptions.Default);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(19_724, "2024-01-02")]
    [InlineData(0, "1970-01-01")]
    [InlineData(-1, "1969-12-31")]
    [InlineData(-25_567, "1900-01-01")]
    [InlineData(-719_162, "0001-01-01")]
    [InlineData(2_932_896, "9999-12-31")]
    [InlineData(19_782, "2024-02-29")]
    public void ValueIsADateTimeAtMidnightAndStringIsTheIsoDate(int days, string expected)
    {
        _converter.Bind(UnitBatches.Dates(days));
        var expectedDate = DateTime.ParseExact(expected, "yyyy-MM-dd", CultureInfo.InvariantCulture);

        var value = Assert.IsType<DateTime>(_converter.GetValue(0));

        Assert.Equal(expectedDate, value);
        Assert.Equal(TimeSpan.Zero, value.TimeOfDay);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
        Assert.Equal(value, _converter.Get<DateTime>(0));
        Assert.Equal(expected, _converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDateTime()
    {
        Assert.Equal(typeof(DateTime), _converter.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringIgnoresTheCurrentCulture()
    {
        _converter.Bind(UnitBatches.Dates(19_724));
        using var _ = CultureScope.Set("th-TH");
        Assert.Equal("2024-01-02", _converter.Get<string>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("YYYY-MM-DD", "2024-01-02")]
    [InlineData("MM/DD/YYYY", "01/02/2024")]
    [InlineData("DD-MON-YYYY", "02-Jan-2024")]
    [InlineData("MMMM DD, YYYY DY", "January 02, 2024 Tue")]
    [InlineData("\"Day\" DD", "Day 02")]
    public void StringIsTheDateInTheSessionDateOutputFormatInEveryCulture(string format, string expected)
    {
        var converter = Bound(ConversionOptions.Default with { DateOutputFormat = format }, 19_724);
        var chars = new char[expected.Length];
        using var _ = CultureScope.Set("de-DE");
        Assert.Equal(expected, converter.Get<string>(0));
        Assert.Equal(expected.Length, converter.GetChars(0, 0, chars, 0, chars.Length));
        Assert.Equal(expected, new string(chars));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsFollowTheString()
    {
        _converter.Bind(UnitBatches.Dates(19_724));
        var bytes = new byte[5];
        var chars = new char[5];

        Assert.Equal(10, _converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(5, _converter.GetBytes(0, 5, bytes, 0, 5));
        Assert.Equal("01-02", Encoding.UTF8.GetString(bytes));
        Assert.Equal(10, _converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(5, _converter.GetChars(0, 5, chars, 0, 5));
        Assert.Equal("01-02", new string(chars));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsAConversionErrorBecauseTheTextIsLongerThanOneCharacter()
    {
        _converter.Bind(UnitBatches.Dates(19_724));

        ConversionAssert.Fails(() => _converter.Get<char>(0), "DATE", typeof(char));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(19_724)]
    [InlineData(-1)]
    [InlineData(-719_162)]
    [InlineData(2_932_896)]
    public void WideNumbersAreTheDayCount(int days)
    {
        _converter.Bind(UnitBatches.Dates(days));

        Assert.Equal(days, _converter.Get<int>(0));
        Assert.Equal(days, _converter.Get<long>(0));
        Assert.Equal(days, _converter.Get<decimal>(0));
        Assert.Equal(days, _converter.Get<double>(0));
        Assert.Equal(days, _converter.Get<float>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(short.MaxValue)]
    [InlineData(short.MinValue)]
    [InlineData(-25_567)]
    public void Int16IsTheDayCountWhenItFits(int days)
    {
        _converter.Bind(UnitBatches.Dates(days));

        Assert.Equal((short)days, _converter.Get<short>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(short.MaxValue + 1)]
    [InlineData(short.MinValue - 1)]
    public void Int16IsAConversionErrorWhenTheDayCountDoesNotFit(int days)
    {
        _converter.Bind(UnitBatches.Dates(days));

        ConversionAssert.Fails(() => _converter.Get<short>(0), "DATE", typeof(short));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(byte.MinValue)]
    [InlineData(byte.MaxValue)]
    public void ByteIsTheDayCountWhenItFits(int days)
    {
        _converter.Bind(UnitBatches.Dates(days));

        Assert.Equal((byte)days, _converter.Get<byte>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(byte.MaxValue + 1)]
    [InlineData(-1)]
    public void ByteIsAConversionErrorWhenTheDayCountDoesNotFit(int days)
    {
        _converter.Bind(UnitBatches.Dates(days));

        ConversionAssert.Fails(() => _converter.Get<byte>(0), "DATE", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanIsTrueWhenTheDayCountStartsWithOne()
    {
        _converter.Bind(UnitBatches.Dates(19_724, 0, -1, 2_932_896));

        Assert.True(_converter.Get<bool>(0));
        Assert.False(_converter.Get<bool>(1));
        Assert.False(_converter.Get<bool>(2));
        Assert.False(_converter.Get<bool>(3));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidAndTimeSpanAreConversionErrors()
    {
        _converter.Bind(UnitBatches.Dates(19_724));

        ConversionAssert.Fails(() => _converter.Get<Guid>(0), "DATE", typeof(Guid));
        ConversionAssert.Fails(() => _converter.Get<TimeSpan>(0), "DATE", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsDbNullStringIsNullAndOtherGettersFail()
    {
        _converter.Bind(UnitBatches.Dates((int?)null));

        Assert.Equal(DBNull.Value, _converter.GetValue(0));
        Assert.Null(_converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => _converter.Get<DateTime>(0), "DATE", typeof(DateTime));
        ConversionAssert.FailsForNull(() => _converter.Get<char>(0), "DATE", typeof(char));
        ConversionAssert.FailsForNull(() => _converter.Get<int>(0), "DATE", typeof(int));
        ConversionAssert.FailsForNull(() => _converter.Get<short>(0), "DATE", typeof(short));
        ConversionAssert.FailsForNull(() => _converter.Get<byte>(0), "DATE", typeof(byte));
        ConversionAssert.FailsForNull(() => _converter.Get<decimal>(0), "DATE", typeof(decimal));
        ConversionAssert.FailsForNull(() => _converter.Get<bool>(0), "DATE", typeof(bool));
        ConversionAssert.FailsForNull(() => _converter.GetBytes(0, 0, null, 0, 0), "DATE", typeof(byte[]));
        ConversionAssert.FailsForNull(() => _converter.GetChars(0, 0, null, 0, 0), "DATE", typeof(char[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        _converter.Bind(UnitBatches.Dates(19_724));

        _converter.Unbind();

        Assert.True(_converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnotherArrowTypeIsAnInternalError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => _converter.Bind(UnitBatches.Int64(19_724)));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonKeepsTheIsoStringButCopiesTheDayCount()
    {
        var converter = Bound(OldJson, 19_724);
        var chars = new char[5];

        Assert.Equal("2024-01-02", converter.Get<string>(0));
        Assert.Equal('2', converter.Get<char>(0));
        Assert.Equal(5, converter.GetChars(0, 0, chars, 0, chars.Length));
        Assert.Equal("19724", new string(chars));
        Assert.Equal(5, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(19_724L, converter.Get<long>(0));
        Assert.True(converter.Get<bool>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldStringUsesTheCalendarOfTheCurrentCulture(bool arrow)
    {
        var converter = Bound(arrow ? OldArrow : OldJson, 19_724);
        using var _ = CultureScope.Set("th-TH");
        Assert.Equal("2567-01-02", converter.Get<string>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, "MM/DD/YYYY", "01.02.2024")]
    [InlineData(true, "MM/DD/YYYY", "01.02.2024")]
    [InlineData(false, "DD-MON-YYYY", "02-1ON-2024")]
    [InlineData(false, "MMMM DD, YYYY DY", "Januar 02, 2024 224")]
    [InlineData(false, "\"Day\" DD", "day 02")]
    public void OldStringIsTheSessionFormatReadAsADotNetFormatInTheCurrentCulture(bool arrow, string format, string expected)
    {
        var converter = Bound((arrow ? OldArrow : OldJson) with { DateOutputFormat = format }, 19_724);
        using var _ = CultureScope.Set("de-DE");
        Assert.Equal(expected, converter.Get<string>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldStringIsTheDefaultTextWhereTheSessionFormatIsNotAValidDotNetFormat(bool arrow)
    {
        var converter = new DateColumnConverter((arrow ? OldArrow : OldJson) with { DateOutputFormat = "YYYY'MM" });
        converter.Bind(UnitBatches.Dates(19_724, 19_782));

        Assert.Equal("2024'01", converter.Get<string>(0));
        Assert.Equal("2024'02", converter.Get<string>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonNarrowIntegersThatDoNotFitAreConversionErrors()
    {
        var converter = Bound(OldJson, 19_724);

        Assert.Equal((short)19_724, converter.Get<short>(0));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "DATE", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowCopiesTheDateTimeInTheCurrentCulture()
    {
        var converter = Bound(OldArrow, 19_724);
        using var _ = CultureScope.Set("de-DE");
        const string expected = "02.01.2024 00:00:00";
        var bytes = new byte[expected.Length];

        Assert.Equal("2024-01-02", converter.Get<string>(0));
        Assert.Equal(expected.Length, converter.GetBytes(0, 0, bytes, 0, bytes.Length));
        Assert.Equal(expected, Encoding.ASCII.GetString(bytes));
        Assert.Equal(expected.Length, converter.GetChars(0, 0, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNumericBooleanAndCharAreConversionErrors()
    {
        var converter = Bound(OldArrow, 19_724);

        ConversionAssert.Fails(() => converter.Get<decimal>(0), "DATE", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(0), "DATE", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "DATE", typeof(float));
        ConversionAssert.Fails(() => converter.Get<long>(0), "DATE", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "DATE", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "DATE", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "DATE", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "DATE", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "DATE", typeof(char));
        Assert.Equal(new DateTime(2024, 1, 2, 0, 0, 0, DateTimeKind.Unspecified), converter.Get<DateTime>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldGuidIsAConversionError(bool arrow)
    {
        var converter = Bound(arrow ? OldArrow : OldJson, 19_724);

        ConversionAssert.Fails(() => converter.Get<Guid>(0), "DATE", typeof(Guid));
    }

    private static DateColumnConverter Bound(ConversionOptions options, int days)
    {
        var converter = new DateColumnConverter(options);
        converter.Bind(UnitBatches.Dates(days));
        return converter;
    }
}
