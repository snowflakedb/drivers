using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Unit;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Collection(ProcessEnvironmentCollection.Name)]
[Trait("Category", "Unit")]
public sealed class OldConversionEnvironmentTest : IDisposable
{
    private readonly string? _previous = Environment.GetEnvironmentVariable(OldConversionEnvironment.VariableName);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, false)]
    [InlineData("1", true)]
    public void TheEnvironmentVariableIsReadWhenAResultIsResolved(string? value, bool enabled)
    {
        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, value))
        {
            Assert.Equal(enabled, OldConversionEnvironment.IsEnabled());
            var options = ConversionOptions.Resolve(new ResultSetDescriptor { QueryResultFormat = "arrow" }, numberOverflowAsString: false);
            Assert.Equal(enabled, options.OldConversions);
            Assert.Equal(ResultShape.Arrow, options.Shape);
            Assert.Equal(enabled ? ConversionMode.OldArrow : ConversionMode.Default, options.Mode);
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnAbsentFormatStaysJsonWhenTheFlagIsOn()
    {
        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, "1"))
        {
            var options = ConversionOptions.Resolve(new ResultSetDescriptor(), numberOverflowAsString: false);

            Assert.True(options.OldConversions);
            Assert.Equal(ResultShape.Json, options.Shape);
            Assert.Equal(ConversionMode.OldJson, options.Mode);
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonOnTheNewDriverIsTheFlagAndTheJsonLaneTogether()
    {
        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, "1"))
        using (ProcessEnvironment.Override("QUERY_RESULT_FORMAT", "JSON"))
            Assert.True(OldConversionsFlag.IsOldJsonOnNewDriver);

        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, "1"))
        using (ProcessEnvironment.Override("QUERY_RESULT_FORMAT", null))
            Assert.False(OldConversionsFlag.IsOldJsonOnNewDriver);

        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, null))
        using (ProcessEnvironment.Override("QUERY_RESULT_FORMAT", "JSON"))
            Assert.False(OldConversionsFlag.IsOldJsonOnNewDriver);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EnablingTheFlagLastsUntilTheScopeIsDisposed()
    {
        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, null))
        {
            using (OldConversionsFlag.Enable())
                Assert.True(OldConversionsFlag.IsEnabled);

            Assert.False(OldConversionsFlag.IsEnabled);
        }

        using (ProcessEnvironment.Override(OldConversionEnvironment.VariableName, "true"))
        {
            using (OldConversionsFlag.Enable())
                Assert.True(OldConversionsFlag.IsEnabled);

            Assert.Equal("true", Environment.GetEnvironmentVariable(OldConversionEnvironment.VariableName));
            OldConversionsFlag.Clear();
            Assert.False(OldConversionsFlag.IsEnabled);
        }
    }

    public void Dispose() => ProcessEnvironment.Set(OldConversionEnvironment.VariableName, _previous);
}
