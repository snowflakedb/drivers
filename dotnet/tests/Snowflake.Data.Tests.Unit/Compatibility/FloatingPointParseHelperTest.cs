using System.Globalization;
using Snowflake.Data.Compatibility;

namespace Snowflake.Data.Tests.Compatibility;

[Trait("Category", "Unit")]
public sealed class FloatingPointParseHelperTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OverflowThrowsMatchesTheRuntimeFloatParse()
    {
        Assert.Equal(!float.TryParse("1e300", NumberStyles.Float, CultureInfo.InvariantCulture, out _), FloatingPointParseHelper.OverflowThrows);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OverflowThrowsMatchesTheRuntimeDoubleParse()
    {
        Assert.Equal(!double.TryParse("1.79769313486232e+308", NumberStyles.Float, CultureInfo.InvariantCulture, out _), FloatingPointParseHelper.OverflowThrows);
    }
}
