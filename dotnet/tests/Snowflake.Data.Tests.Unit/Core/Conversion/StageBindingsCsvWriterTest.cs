using System.Data;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using TimeZoneConverter;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class StageBindingsCsvWriterTest
{
    private static readonly TimeSpan PlusTwoHours = TimeSpan.FromHours(2);

    private readonly SnowflakeDbParameterCollection _parameters = new();

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EachRowIsALineWithOneCellPerParameterInPositionOrder()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "2", DbType = DbType.String, Value = new[] { "a", "b" } });
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", DbType = DbType.Int32, Value = new[] { 1, 2 } });

        Assert.Equal("\"1\",\"a\"\n\"2\",\"b\"\n", Write());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsAnEmptyUnquotedCellAndOtherTextIsQuoted()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", DbType = DbType.String, Value = new[] { "say \"hi\"", string.Empty, null, "x,y\nz" } });

        Assert.Equal("\"say \"\"hi\"\"\"\n\"\"\n\n\"x,y\nz\"\n", Write());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DateIsWrittenAsADateLiteral()
    {
        AddArray(SFDataType.DATE, new DateTime(2024, 2, 29), new DateTime(1969, 12, 31));

        Assert.Equal("\"2024-02-29\"\n\"1969-12-31\"\n", Write());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimeIsWrittenAsATimeLiteralWithSevenFractionalDigits()
    {
        AddArray(SFDataType.TIME, new TimeSpan(13, 45, 30) + TimeSpan.FromTicks(1234567), TimeSpan.Zero);

        Assert.Equal("\"13:45:30.1234567\"\n\"00:00:00.0000000\"\n", Write());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampNtzIsWrittenAsItsWallClockTime()
    {
        AddArray(
            SFDataType.TIMESTAMP_NTZ,
            new DateTime(2024, 2, 29, 13, 45, 30).AddTicks(1234567),
            new DateTime(1969, 12, 31, 23, 59, 59, 500),
            new DateTime(9999, 12, 31, 23, 59, 59).AddTicks(9999999));

        Assert.Equal("\"2024-02-29 13:45:30.1234567\"\n\"1969-12-31 23:59:59.5000000\"\n\"9999-12-31 23:59:59.9999999\"\n", Write());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampLtzIsWrittenAsItsInstantInTheSessionTimeZone()
    {
        AddArray(
            SFDataType.TIMESTAMP_LTZ,
            new DateTimeOffset(2024, 2, 29, 13, 45, 30, PlusTwoHours),
            new DateTimeOffset(2024, 7, 1, 12, 0, 0, TimeSpan.Zero));

        Assert.Equal(
            "\"2024-02-29 03:45:30.0000000 -08:00\"\n\"2024-07-01 05:00:00.0000000 -07:00\"\n",
            Write(TZConvert.GetTimeZoneInfo("America/Los_Angeles")));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampLtzBeforeTheCalendarInTheSessionTimeZoneKeepsItsInstantWithAZeroOffset()
    {
        AddArray(SFDataType.TIMESTAMP_LTZ, DateTimeOffset.MinValue, DateTimeOffset.MaxValue);

        Assert.Equal(
            "\"0001-01-01 00:00:00.0000000 +00:00\"\n\"9999-12-31 15:59:59.9999999 -08:00\"\n",
            Write(TZConvert.GetTimeZoneInfo("America/Los_Angeles")));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampLtzAfterTheCalendarInTheSessionTimeZoneKeepsItsInstantWithAZeroOffset()
    {
        var tokyo = TZConvert.GetTimeZoneInfo("Asia/Tokyo");
        // IANA data gives Tokyo +09:18 local mean time in year 1; Windows data gives +09:00.
        var earliest = DateTimeOffset.MinValue.ToOffset(tokyo.GetUtcOffset(DateTime.MinValue));
        AddArray(SFDataType.TIMESTAMP_LTZ, DateTimeOffset.MinValue, DateTimeOffset.MaxValue);

        Assert.Equal(
            $"\"{earliest.ToString("yyyy-MM-dd HH:mm:ss.fffffff zzz", CultureInfo.InvariantCulture)}\"\n\"9999-12-31 23:59:59.9999999 +00:00\"\n",
            Write(tokyo));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("en-GB")]
    [InlineData("de-DE")]
    public void TemporalValuesAreWrittenTheSameInEveryCulture(string culture)
    {
        _parameters.Add(new SnowflakeDbParameter("1", SFDataType.DATE) { Value = new[] { new DateTime(2024, 2, 1) } });
        _parameters.Add(new SnowflakeDbParameter("2", SFDataType.TIME) { Value = new[] { new TimeSpan(13, 45, 30) } });
        _parameters.Add(new SnowflakeDbParameter("3", SFDataType.TIMESTAMP_TZ) { Value = new[] { new DateTimeOffset(2024, 2, 1, 13, 45, 30, PlusTwoHours) } });
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo(culture);
        try
        {
            Assert.Equal("\"2024-02-01\",\"13:45:30.0000000\",\"2024-02-01 13:45:30.0000000 +02:00\"\n", Write());
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampTzIsWrittenAsItsWallClockTimeWithItsOffset()
    {
        AddArray(
            SFDataType.TIMESTAMP_TZ,
            new DateTimeOffset(2024, 2, 29, 13, 45, 30, PlusTwoHours),
            new DateTimeOffset(1969, 12, 31, 23, 0, 0, TimeSpan.FromMinutes(-330)));

        Assert.Equal("\"2024-02-29 13:45:30.0000000 +02:00\"\n\"1969-12-31 23:00:00.0000000 -05:30\"\n", Write());
    }

    private void AddArray<T>(SFDataType type, params T[] values) =>
        _parameters.Add(new SnowflakeDbParameter("1", type) { Value = values });

    private string Write(TimeZoneInfo? sessionTimeZone = null) =>
        Encoding.UTF8.GetString(StageBindingsCsvWriter.Write(ParameterBindings.Resolve(_parameters), sessionTimeZone ?? TimeZoneInfo.Utc));
}
