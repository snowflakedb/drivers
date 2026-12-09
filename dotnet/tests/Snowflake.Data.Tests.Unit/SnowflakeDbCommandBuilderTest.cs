using System.Reflection;
using Snowflake.Data.Client;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit;

[Trait("Category", "Unit")]
public class SnowflakeDbCommandBuilderTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultQuoteConstantsAreNotPublic()
    {
        Skip.OnOldDriver("BD#command-builder-default-quote-constants-removed", "pins the new driver's behavior");

        var publicStaticFields = typeof(SnowflakeDbCommandBuilder)
            .GetFields(BindingFlags.Public | BindingFlags.Static)
            .Select(field => field.Name)
            .ToList();

        Assert.DoesNotContain("DEFAULT_QUOTE_PREFIX", publicStaticFields);
        Assert.DoesNotContain("DEFAULT_QUOTE_SUFFIX", publicStaticFields);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void QuotePrefixAndSuffixDefaultToDoubleQuote()
    {
        Skip.OnOldDriver("BD#command-builder-default-quote-constants-removed", "pins the new driver's behavior");

        var builder = new SnowflakeDbCommandBuilder();

        Assert.Equal("\"", builder.QuotePrefix);
        Assert.Equal("\"", builder.QuoteSuffix);
    }
}
