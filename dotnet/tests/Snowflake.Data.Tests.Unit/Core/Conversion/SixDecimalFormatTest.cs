using System.Globalization;
using System.Text;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class SixDecimalFormatTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0f, "0.000000", 0d)]
    [InlineData(1.5f, "1.500000", 1.5d)]
    [InlineData(-3.125f, "-3.125000", -3.125d)]
    [InlineData(0.1f, "0.100000", 0.1d)]
    [InlineData(1.1234568f, "1.123457", 1.123457d)]
    [InlineData(0.0078125f, "0.007812", 0.007812d)]
    [InlineData(0.0234375f, "0.023438", 0.023438d)]
    [InlineData(-0.0078125f, "-0.007812", -0.007812d)]
    [InlineData(0.0000005f, "0.000000", 0d)]
    [InlineData(7e-7f, "0.000001", 0.000001d)]
    [InlineData(0.0000015f, "0.000002", 0.000002d)]
    [InlineData(1e-10f, "0.000000", 0d)]
    [InlineData(float.Epsilon, "0.000000", 0d)]
    [InlineData(8388607.5f, "8388607.500000", 8388607.5d)]
    [InlineData(16777215f, "16777215.000000", 16777215d)]
    [InlineData(16777216f, "16777216.000000", 16777216d)]
    [InlineData(123456789.123f, "123456792.000000", 123456792d)]
    [InlineData(1e10f, "10000000000.000000", 10000000000d)]
    [InlineData(1e19f, "9999999980506447872.000000", 9999999980506447872d)]
    [InlineData(2e19f, "19999999961012895744.000000", 19999999961012895744d)]
    [InlineData(1e30f, "1000000015047466219876688855040.000000", 1.0000000150474662E+30d)]
    [InlineData(float.MaxValue, "340282346638528859811704183484516925440.000000", 3.4028234663852886E+38d)]
    [InlineData(float.MinValue, "-340282346638528859811704183484516925440.000000", -3.4028234663852886E+38d)]
    public void TextAndValueAreTheExactValueRoundedToSixDecimals(float value, string text, double rounded)
    {
        Assert.Equal(text, Text(value));
        Assert.Equal(rounded, SixDecimalFormat.Value(value));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NegativeZeroAndANegativeValueThatRoundsToZeroKeepTheSign()
    {
        Assert.Equal("-0.000000", Text(-0f));
        Assert.Equal("-0.000000", Text(-1e-30f));
        Assert.Equal(BitConverter.DoubleToInt64Bits(-0d), BitConverter.DoubleToInt64Bits(SixDecimalFormat.Value(-0f)));
        Assert.Equal(BitConverter.DoubleToInt64Bits(-0d), BitConverter.DoubleToInt64Bits(SixDecimalFormat.Value(-1e-30f)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NaNAndTheInfinitiesAreTheirInvariantText()
    {
        Assert.Equal("NaN", Text(float.NaN));
        Assert.Equal("Infinity", Text(float.PositiveInfinity));
        Assert.Equal("-Infinity", Text(float.NegativeInfinity));
        Assert.True(double.IsNaN(SixDecimalFormat.Value(float.NaN)));
        Assert.Equal(double.PositiveInfinity, SixDecimalFormat.Value(float.PositiveInfinity));
        Assert.Equal(double.NegativeInfinity, SixDecimalFormat.Value(float.NegativeInfinity));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TextIsTheFixedFormatOfARuntimeWhoseFixedFormatIsExact()
    {
        Skip.When(!RuntimeNumbers.FixedFormatIsExact, "The runtime's \"F\" text is not exact");

        var random = new Random(11);
        var bytes = new byte[4];
        for (var i = 0; i < 300_000; i++)
        {
            random.NextBytes(bytes);
            var value = (i % 2) switch
            {
                0 => BitConverter.ToSingle(bytes, 0),
                _ => (float)(random.NextDouble() * Math.Pow(10, random.Next(-7, 9)) * (random.Next(2) == 0 ? 1 : -1)),
            };
            if (float.IsNaN(value) || float.IsInfinity(value))
                continue;

            var expected = ((double)value).ToString("F6", CultureInfo.InvariantCulture);
            Assert.Equal(expected, Text(value));
            Assert.Equal(double.Parse(expected, NumberStyles.Float, CultureInfo.InvariantCulture), SixDecimalFormat.Value(value));
        }
    }

    private static string Text(float value)
    {
        var text = new StringBuilder();
        SixDecimalFormat.Append(text, value);
        return text.ToString();
    }
}
