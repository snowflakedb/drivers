using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class QuotedObjectNameTest
{
    private const string Db = "DB";

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("\"testdb\"", "\"testdb\"")]
    [InlineData(" \"testdb\" ", "\"testdb\"")]
    [InlineData("\"\"\"testDB\"\"\"", "\"\"testDB\"\"")]
    [InlineData("\"\"\"test\"\"DB\"\"\"", "\"\"test\"DB\"\"")]
    [InlineData("\"quoted\"\"Schema\"", "\"quoted\"Schema\"")]
    [InlineData("\"", "\"")]
    public void DoubleQuotedRawValueReplacesParsedValue(string rawValue, string expected)
    {
        _store.SetValue("db", "parsed");

        QuotedObjectName.Instance.OnWrite(new DsnParamContext(Db, rawValue, NullLogger.Instance), _store);

        Assert.Equal(expected, ((IReadOnlyDsnParamStore)_store).TryGetValue("DB", out var value) ? value : throw new KeyNotFoundException("DB"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("testdb")]
    [InlineData(" testdb ")]
    [InlineData("'\"MyDb\"'")]
    [InlineData("'MyDb'")]
    public void RawValueNotInDoubleQuotesKeepsParsedValue(string rawValue)
    {
        _store.SetValue("db", "parsed");

        QuotedObjectName.Instance.OnWrite(new DsnParamContext(Db, rawValue, NullLogger.Instance), _store);

        Assert.Equal("parsed", ((IReadOnlyDsnParamStore)_store).TryGetValue("DB", out var value) ? value : throw new KeyNotFoundException("DB"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueWithoutRawFormIsKept()
    {
        _store.SetValue("DB", "\"MyDb\"");

        QuotedObjectName.Instance.OnWrite(new DsnParamContext(Db, null, NullLogger.Instance), _store);

        Assert.Equal("\"MyDb\"", ((IReadOnlyDsnParamStore)_store).TryGetValue("DB", out var value) ? value : throw new KeyNotFoundException("DB"));
    }
}
