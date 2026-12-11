using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class ConversionOptionsTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbsentEmptyAndUnknownFormatsAreJsonAndArrowIsCaseInsensitive()
    {
        Assert.Equal(ResultShape.Json, ConversionOptions.ShapeOf(new ResultSetDescriptor()));
        Assert.False(new ResultSetDescriptor().HasQueryResultFormat);

        Assert.Equal(ResultShape.Json, ConversionOptions.ShapeOf(Format(string.Empty)));
        Assert.Equal(ResultShape.Json, ConversionOptions.ShapeOf(Format("json")));
        Assert.Equal(ResultShape.Json, ConversionOptions.ShapeOf(Format("JSON")));
        Assert.Equal(ResultShape.Json, ConversionOptions.ShapeOf(Format("nope")));
        Assert.Equal(ResultShape.Arrow, ConversionOptions.ShapeOf(Format("arrow")));
        Assert.Equal(ResultShape.Arrow, ConversionOptions.ShapeOf(Format("ARROW")));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, false)]
    [InlineData("", false)]
    [InlineData("   ", false)]
    [InlineData("0", false)]
    [InlineData("false", false)]
    [InlineData("FALSE", false)]
    [InlineData("garbage", false)]
    [InlineData("1", true)]
    [InlineData(" 1 ", true)]
    [InlineData("true", true)]
    [InlineData("TRUE", true)]
    [InlineData(" True ", true)]
    public void ParseAcceptsOnlyOneAndTrue(string? value, bool enabled) =>
        Assert.Equal(enabled, OldConversionEnvironment.Parse(value));

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultModeIgnoresTheShape()
    {
        Assert.Equal(ConversionMode.Default, new ConversionOptions(false, ResultShape.Json).Mode);
        Assert.Equal(ConversionMode.Default, new ConversionOptions(false, ResultShape.Arrow).Mode);
        Assert.Equal(ConversionMode.OldJson, new ConversionOptions(true, ResultShape.Json).Mode);
        Assert.Equal(ConversionMode.OldArrow, new ConversionOptions(true, ResultShape.Arrow).Mode);
    }

    private static ResultSetDescriptor Format(string format) => new() { QueryResultFormat = format };
}
