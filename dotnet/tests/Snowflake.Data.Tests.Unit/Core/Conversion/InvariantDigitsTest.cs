using System.Globalization;
using System.Text;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class InvariantDigitsTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0, "0")]
    [InlineData(7, "7")]
    [InlineData(-1, "-1")]
    [InlineData(1000000, "1000000")]
    [InlineData(int.MaxValue, "2147483647")]
    [InlineData(int.MinValue, "-2147483648")]
    public void IntIsItsInvariantDigitsWithAHyphenMinus(int value, string expected)
    {
        InCulture(TestCultures.UnicodeMinus(), () =>
        {
            var text = new StringBuilder("x");

            InvariantDigits.Append(text, value);

            Assert.Equal("x" + expected, text.ToString());
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0UL, 1, "0")]
    [InlineData(0UL, 6, "000000")]
    [InlineData(42UL, 6, "000042")]
    [InlineData(999999UL, 6, "999999")]
    [InlineData(1234567UL, 6, "1234567")]
    [InlineData(ulong.MaxValue, 1, "18446744073709551615")]
    [InlineData(1UL, 20, "00000000000000000001")]
    public void UnsignedValueIsPaddedWithZerosToTheMinimumDigits(ulong value, int minimumDigits, string expected)
    {
        var text = new StringBuilder();

        InvariantDigits.Append(text, value, minimumDigits);

        Assert.Equal(expected, text.ToString());
    }

    private static void InCulture(CultureInfo culture, Action test)
    {
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = culture;
        try
        {
            test();
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }
}
