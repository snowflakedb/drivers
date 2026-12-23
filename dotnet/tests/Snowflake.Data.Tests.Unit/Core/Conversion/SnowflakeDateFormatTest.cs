using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class SnowflakeDateFormatTest
{
    private static readonly DateTime Wednesday = new(2005, 6, 15);
    private static readonly DateTime SundayTheFifth = new(2005, 6, 5);
    private static readonly DateTime Afternoon = new DateTime(2005, 6, 15, 14, 45, 30).AddTicks(1_234_567);

    public static TheoryData<string, string, string> SharedDateCases()
    {
        using var stream = typeof(SnowflakeDateFormatTest).Assembly.GetManifestResourceStream("date_cases.json")!;
        var data = new TheoryData<string, string, string>();
        foreach (var dateCase in JsonSerializer.Deserialize<DateCase[]>(stream)!)
            data.Add(dateCase.Format, dateCase.Date, dateCase.Expected);
        return data;
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(SharedDateCases))]
    public void DatesRenderAsTheSfOutputFormatCrateRendersThem(string format, string date, string expected)
    {
        var value = DateTime.ParseExact(date, "yyyy-MM-dd", CultureInfo.InvariantCulture);

        Assert.Equal(expected, Render(format, value));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("HH24:MI:SS", "14:45:30")]
    [InlineData("HH12", "02")]
    [InlineData("H12", "2")]
    [InlineData("AM", "PM")]
    [InlineData("P", "P")]
    [InlineData("FF", "")]
    [InlineData("FF1", "1")]
    [InlineData("FF7", "1234567")]
    [InlineData("FF9", "123456700")]
    [InlineData("FF10", "10")]
    [InlineData("FF3X", "123X")]
    [InlineData("H12:ME P", "2:45 P")]
    [InlineData("MONTH", "JunT14")]
    [InlineData("DY, DD MON YYYY HH12:MI:SS AM", "Wed, 15 Jun 2005 02:45:30 PM")]
    public void TimeElementsRenderTheTimeOfDay(string format, string expected)
    {
        Assert.Equal(expected, Render(format, Afternoon));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NamesAreEnglishInEveryCulture()
    {
        using var _ = CultureScope.Set("de-DE");
        Assert.Equal("Fri 17-May-2013", Render("DY DD-MON-YYYY", new DateTime(2013, 5, 17)));
        Assert.Equal("March", Render("MMMM", new DateTime(2013, 3, 1)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OneCompiledFormatRendersManyValues()
    {
        var format = SnowflakeDateFormat.Compile("DD/MM/YYYY");

        Assert.Equal("15/06/2005", format.Format(Wednesday));
        Assert.Equal("05/06/2005", format.Format(SundayTheFifth));
    }

    private static string Render(string format, DateTime value) => SnowflakeDateFormat.Compile(format).Format(value);

    private sealed record DateCase(
        [property: JsonPropertyName("format")] string Format,
        [property: JsonPropertyName("date")] string Date,
        [property: JsonPropertyName("expected")] string Expected);
}
