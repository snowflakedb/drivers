using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class TrimValueTest
{
    private static readonly DsnParamContext Context = new("PORT", null, NullLogger.Instance);

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(" 443 ", "443")]
    [InlineData("\t true\n", "true")]
    [InlineData("443", "443")]
    [InlineData("   ", "")]
    [InlineData("", "")]
    public void SurroundingWhitespaceIsRemoved(string value, string expected)
    {
        _store.SetValue("port", value);

        TrimValue.Instance.OnWrite(Context, _store);

        Assert.Equal(expected, ((IReadOnlyDsnParamStore)_store).TryGetValue("PORT", out var value1) ? value1 : throw new KeyNotFoundException("PORT"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbsentValueStaysAbsent()
    {
        TrimValue.Instance.OnWrite(Context, _store);

        Assert.Empty(_store.Keys);
    }
}
