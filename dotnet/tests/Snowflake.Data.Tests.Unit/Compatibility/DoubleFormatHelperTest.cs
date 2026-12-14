using System.Globalization;
using Snowflake.Data.Compatibility;

namespace Snowflake.Data.Tests.Compatibility;

[Trait("Category", "Unit")]
public sealed class DoubleFormatHelperTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0d, "0")]
    [InlineData(0.1, "0.1")]
    [InlineData(0.30000000000000004, "0.30000000000000004")]
    [InlineData(-2.5, "-2.5")]
    [InlineData(Math.PI, "3.141592653589793")]
    [InlineData(0.3333333333333333, "0.3333333333333333")]
    [InlineData(1e15, "1000000000000000")]
    [InlineData(-1e15, "-1000000000000000")]
    [InlineData(1e16, "10000000000000000")]
    [InlineData(1.5e16, "15000000000000000")]
    [InlineData(12345678901234568d, "12345678901234568")]
    [InlineData(9007199254740992d, "9007199254740992")]
    [InlineData(1e17, "1E+17")]
    [InlineData(1.2345678901234568e17, "1.2345678901234568E+17")]
    [InlineData(1e300, "1E+300")]
    [InlineData(double.MaxValue, "1.7976931348623157E+308")]
    [InlineData(double.MinValue, "-1.7976931348623157E+308")]
    [InlineData(0.0001, "0.0001")]
    [InlineData(1e-5, "1E-05")]
    [InlineData(1e-300, "1E-300")]
    [InlineData(2.2250738585072014e-308, "2.2250738585072014E-308")]
    [InlineData(double.Epsilon, "5E-324")]
    [InlineData(double.NaN, "NaN")]
    [InlineData(double.PositiveInfinity, "Infinity")]
    [InlineData(double.NegativeInfinity, "-Infinity")]
    public void IsTheShortestInvariantTextOnEveryFramework(double value, string text)
    {
        Assert.Equal(text, DoubleFormatHelper.ToRoundTripString(value));
        Assert.Equal(text, DoubleFormatHelper.ShortestGeneralText(value));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeepsTheSignOfNegativeZero()
    {
        var negativeZero = BitConverter.Int64BitsToDouble(long.MinValue);

        Assert.Equal("-0", DoubleFormatHelper.ToRoundTripString(negativeZero));
        Assert.Equal("-0", DoubleFormatHelper.ShortestGeneralText(negativeZero));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SubnormalHasFewerDigitsThanG17()
    {
        var value = -3.2653958159094167e-310;
        foreach (var text in new[] { DoubleFormatHelper.ToRoundTripString(value), DoubleFormatHelper.ShortestGeneralText(value) })
        {
            Assert.Equal(value, double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture));
            Assert.True(text.Length < value.ToString("G17", CultureInfo.InvariantCulture).Length, text);
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParsesBackToTheSameDouble()
    {
        var random = new Random(42);
        var bytes = new byte[8];
        for (var i = 0; i < 100_000; i++)
        {
            random.NextBytes(bytes);
            var value = BitConverter.ToDouble(bytes, 0);
            AssertParsesBack(value, DoubleFormatHelper.ToRoundTripString(value));
            AssertParsesBack(value, DoubleFormatHelper.ShortestGeneralText(value));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ShortestGeneralTextIsTheRoundTripFormatOfARuntimeWhoseRoundTripIsShortest()
    {
        Skip.When(!RuntimeNumbers.RoundTripFormatIsShortest, "The runtime's \"R\" text is not the shortest round-trip text");

        var random = new Random(7);
        var bytes = new byte[8];
        for (var i = 0; i < 300_000; i++)
        {
            random.NextBytes(bytes);
            var value = (i % 3) switch
            {
                0 => BitConverter.ToDouble(bytes, 0),
                1 => Math.Round(random.NextDouble() * Math.Pow(10, random.Next(-8, 22)), random.Next(0, 6)),
                _ => BitConverter.Int64BitsToDouble((BitConverter.ToInt64(bytes, 0) & 0x000FFFFFFFFFFFFFL) | (random.Next(2) == 0 ? 0L : long.MinValue)),
            };
            Assert.Equal(value.ToString("R", CultureInfo.InvariantCulture), DoubleFormatHelper.ShortestGeneralText(value));
        }
    }

    private static void AssertParsesBack(double value, string text)
    {
        var parsed = double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
        if (double.IsNaN(value))
            Assert.True(double.IsNaN(parsed));
        else
            Assert.Equal(BitConverter.DoubleToInt64Bits(value), BitConverter.DoubleToInt64Bits(parsed));
    }
}
