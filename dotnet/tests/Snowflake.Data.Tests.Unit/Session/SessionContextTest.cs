using Snowflake.Data.Core.Session;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Session;

[Trait("Category", "Unit")]
public sealed class SessionContextTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("DB", "DB")]
    [InlineData("DB", "db")]
    [InlineData("My_Db", "MY_DB")]
    public void AnUnquotedValueIsComparedIgnoringCase(string initial, string current)
    {
        Assert.False(Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("DB", "OTHER")]
    [InlineData("DB", "DB2")]
    public void AnUnquotedValueThatDiffersIsAChange(string initial, string current)
    {
        Assert.True(Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("\"MyDb\"", "\\\"MyDb\\\"", false)]
    [InlineData("\"MyDb\"", "\\\"MYDB\\\"", true)]
    [InlineData("MyDb", "\\\"MyDb\\\"", true)]
    public void AnEscapedQuotedCurrentValueIsUnescapedAndComparedWithCase(string initial, string current, bool changed)
    {
        Assert.Equal(changed, Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("\"MyDb\"", "\"MyDb\"", false)]
    [InlineData("\"MyDb\"", "\"MYDB\"", true)]
    [InlineData("\"MyDb\"", "MyDb", true)]
    public void AnInitialValueThatStartsWithAQuoteIsComparedWithCase(string initial, string current, bool changed)
    {
        Assert.Equal(changed, Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("\\\"\\\"", "\"\"", false)]
    [InlineData("\\\"", "\\\"", false)]
    public void AnEscapedQuotedValueNeedsAtLeastFourCharacters(string current, string initial, bool changed)
    {
        Assert.Equal(changed, Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, "DB")]
    [InlineData("", "DB")]
    [InlineData("DB", null)]
    [InlineData("DB", "")]
    [InlineData(null, null)]
    public void AValueThatIsMissingOnEitherSideIsNotAChange(string? initial, string? current)
    {
        Assert.False(Database(current).HasChangedFrom(Database(initial)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Database")]
    [InlineData("Schema")]
    [InlineData("Warehouse")]
    [InlineData("Role")]
    public void AChangeOfAnyOfTheFourValuesIsAChange(string field)
    {
        var initial = new SessionContext("DB", "PUBLIC", "WH", "R");
        var current = field switch
        {
            "Database" => initial with { Database = "OTHER" },
            "Schema" => initial with { Schema = "OTHER" },
            "Warehouse" => initial with { Warehouse = "OTHER" },
            _ => initial with { Role = "OTHER" },
        };

        Assert.True(current.HasChangedFrom(initial));
        Assert.False(initial.HasChangedFrom(initial));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FromLeavesAValueThatSfCoreDidNotReportNull()
    {
        var context = SessionContext.From(new ConnectionGetInfoResponse { Database = "DB", Role = string.Empty });

        Assert.Equal(new SessionContext("DB", null, null, string.Empty), context);
    }

    private static SessionContext Database(string? database) => new(database, null, null, null);
}
