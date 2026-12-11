using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class RawConnectionStringTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PairsKeepValuesAsWrittenUnderTrimmedKeys()
    {
        var rawValues = Tokenize("ACCOUNT=a; DB =\"My Db\" ;;role=r;", out var repeatedKeys);

        Assert.Equal(
            new Dictionary<string, string> { ["ACCOUNT"] = "a", ["DB"] = "\"My Db\" ", ["role"] = "r" },
            rawValues);
        Assert.True(rawValues.ContainsKey("ROLE"));
        Assert.Empty(repeatedKeys);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("DB=a=b")]
    [InlineData("DB")]
    [InlineData("")]
    public void PairsThatDoNotSplitIntoKeyAndValueAreSkipped(string connectionString)
    {
        var parsed = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase) { ["DB"] = "a=b" };

        Assert.Empty(RawConnectionString.Tokenize(connectionString, parsed, out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LastPairWinsForRepeatedKeyAndKeyIsReported()
    {
        var rawValues = Tokenize("db=first;account=a; DB =x=y;DB=second", out var repeatedKeys);

        Assert.Equal("second", rawValues["Db"]);
        Assert.Equal(["db"], repeatedKeys.Select(key => key.ToLowerInvariant()));
        Assert.Contains("DB", repeatedKeys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RepeatedKeyWithDifferentSpacingKeepsLastPair()
    {
        Skip.OnOldDriver("BD#object-name-uses-last-pair-however-spaced", "pins the new driver's behavior");
        var rawValues = Tokenize("role=ACCOUNTADMIN; role=PUBLIC", out var repeatedKeys);

        Assert.Equal(new Dictionary<string, string> { ["role"] = "PUBLIC" }, rawValues);
        Assert.Equal(["role"], repeatedKeys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LastPairThatDoesNotSplitIntoKeyAndValueLeavesKeyWithoutRawValue()
    {
        var rawValues = Tokenize("db=\"First\";account=a;DB=x=y", out var repeatedKeys);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, rawValues);
        Assert.Equal(["DB"], repeatedKeys);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("role=PUBLIC;db=\"x;role=ACCOUNTADMIN;y\"", "\"x;role=ACCOUNTADMIN;y\"")]
    [InlineData("role=PUBLIC;db='x;role=ACCOUNTADMIN;y'", "'x;role=ACCOUNTADMIN;y'")]
    [InlineData("role=PUBLIC;db= \"x;role=ACCOUNTADMIN;y\" ", " \"x;role=ACCOUNTADMIN;y\" ")]
    [InlineData("role=PUBLIC;db=\"x\"\";role=ACCOUNTADMIN;y\"", "\"x\"\";role=ACCOUNTADMIN;y\"")]
    [InlineData("role=PUBLIC;db='x\";role=ACCOUNTADMIN;y'", "'x\";role=ACCOUNTADMIN;y'")]
    public void PairInsideQuotedValueIsPartOfThatValue(string connectionString, string expectedDb)
    {
        Skip.OnOldDriver("BD#quoted-values-not-split", "pins the new driver's behavior");
        var rawValues = Tokenize(connectionString, out var repeatedKeys);

        Assert.Equal(new Dictionary<string, string> { ["role"] = "PUBLIC", ["db"] = expectedDb }, rawValues);
        Assert.Empty(repeatedKeys);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("password=ab\"c;role=r")]
    [InlineData("password=ab'c;role=r")]
    [InlineData("password=ab;\"role\"=x;role=r")]
    public void QuoteThatDoesNotStartValueDoesNotQuote(string connectionString)
    {
        var rawValues = Tokenize(connectionString, out _);

        Assert.Equal("r", rawValues["role"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("db='it''s'", "'it''s'")]
    [InlineData("db=\"My\"\"Db\"", "\"My\"\"Db\"")]
    [InlineData("db= plain ", " plain ")]
    public void RawValueThatUnquotesToParsedValueIsKept(string connectionString, string expectedRaw)
    {
        var rawValues = Tokenize(connectionString, out _);

        Assert.Equal(expectedRaw, rawValues["db"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("role=PUBLIC;x===\"'a;role=ACCOUNTADMIN;b='\"")]
    [InlineData("role=PUBLIC;x===\"'a; role = ACCOUNTADMIN ;b='\"")]
    public void PairThatOnlyRawSplitSeesDoesNotKeepRawValue(string connectionString)
    {
        var parsed = RawConnectionString.Parse(connectionString);

        var rawValues = RawConnectionString.Tokenize(connectionString, parsed, out _);

        Assert.Equal("PUBLIC", parsed["role"]);
        Assert.False(rawValues.ContainsKey("role"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RawValueOfKeyMissingFromParsedValuesIsDropped()
    {
        var rawValues = RawConnectionString.Tokenize("role=r;db=d", new Dictionary<string, string> { ["db"] = "d" }, out _);

        Assert.Equal(new Dictionary<string, string> { ["db"] = "d" }, rawValues);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParseKeepsLastValueOfRepeatedKey()
    {
        var parsed = RawConnectionString.Parse("user=first;USER=second");

        Assert.Equal("second", Assert.Single(parsed).Value);
        Assert.Equal("second", parsed["User"]);
    }

    private static Dictionary<string, string> Tokenize(string connectionString, out HashSet<string> repeatedKeys) =>
        RawConnectionString.Tokenize(connectionString, RawConnectionString.Parse(connectionString), out repeatedKeys);
}
