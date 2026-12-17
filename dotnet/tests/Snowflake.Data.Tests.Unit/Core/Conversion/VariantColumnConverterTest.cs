using System.Globalization;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class VariantColumnConverterTest
{
    private const string Variant = "VARIANT";
    private const string QuotedText = "\"abc\"";
    private const string PrettyObject = "{\n  \"a\": 1,\n  \"b\": \"x\"\n}";
    private const string ArrayWithUndefined = "[\n  1,\n  undefined,\n  3\n]";

    private static readonly ConversionMode[] Modes = [ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow];

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScalarAndArrayValuesAreTheirJsonTextInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, QuotedText, ArrayWithUndefined, "null");

            Assert.Equal(QuotedText, Assert.IsType<string>(converter.GetValue(0)));
            Assert.Equal(QuotedText, converter.Get<string>(0));
            Assert.Equal(QuotedText, converter.Get<object>(0));
            Assert.Equal(ArrayWithUndefined, converter.Get<string>(1));
            Assert.False(converter.IsNull(2));
            Assert.Equal("null", converter.GetValue(2));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidParsesAThirtyTwoDigitIntegerAndRejectsAQuotedGuidInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "12345678901234567890123456789012", "\"f47ac10b-58cc-4372-a567-0e02b2c3d479\"", "123", PrettyObject);

            Assert.Equal(new Guid("12345678-9012-3456-7890-123456789012"), converter.Get<Guid>(0));
            ConversionAssert.Fails(() => converter.Get<Guid>(1), Variant, typeof(Guid));
            ConversionAssert.Fails(() => converter.Get<Guid>(2), Variant, typeof(Guid));
            ConversionAssert.Fails(() => converter.Get<Guid>(3), Variant, typeof(Guid));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimeSpanIsAConversionErrorInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "\"01:02:03\"", "01:02:03");

            ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), Variant, typeof(TimeSpan));
            ConversionAssert.Fails(() => converter.Get<TimeSpan>(1), Variant, typeof(TimeSpan));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DateTimeIsAConversionErrorInDefaultAndOldJsonMode()
    {
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson })
        {
            var converter = Load(mode, "1.5", "\"2024-01-02\"", "2024-01-02", "2024-01-02 03:04:05", PrettyObject);

            ConversionAssert.Fails(() => converter.Get<DateTime>(0), Variant, typeof(DateTime));
            ConversionAssert.Fails(() => converter.Get<DateTime>(1), Variant, typeof(DateTime));
            ConversionAssert.Fails(() => converter.Get<DateTime>(2), Variant, typeof(DateTime));
            ConversionAssert.Fails(() => converter.Get<DateTime>(3), Variant, typeof(DateTime));
            ConversionAssert.Fails(() => converter.Get<DateTime>(4), Variant, typeof(DateTime));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsOneUtf16UnitInDefaultModeAndTheFirstUnitInOldMode()
    {
        var standard = Load(ConversionMode.Default, "1", "123", QuotedText, PrettyObject, string.Empty);
        Assert.Equal('1', standard.Get<char>(0));
        ConversionAssert.Fails(() => standard.Get<char>(1), Variant, typeof(char));
        ConversionAssert.Fails(() => standard.Get<char>(2), Variant, typeof(char));
        ConversionAssert.Fails(() => standard.Get<char>(3), Variant, typeof(char));
        ConversionAssert.Fails(() => standard.Get<char>(4), Variant, typeof(char));

        foreach (var mode in new[] { ConversionMode.OldJson, ConversionMode.OldArrow })
        {
            var old = Load(mode, "1", "123", QuotedText, PrettyObject, ArrayWithUndefined, string.Empty);
            Assert.Equal('1', old.Get<char>(0));
            Assert.Equal('1', old.Get<char>(1));
            Assert.Equal('"', old.Get<char>(2));
            Assert.Equal('{', old.Get<char>(3));
            Assert.Equal('[', old.Get<char>(4));
            ConversionAssert.Fails(() => old.Get<char>(5), Variant, typeof(char));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("true", true)]
    [InlineData("false", false)]
    [InlineData("1", true)]
    [InlineData("0", false)]
    public void DefaultAndOldArrowBooleanReadTheJsonLiteralTokens(string text, bool expected)
    {
        Assert.Equal(expected, Load(ConversionMode.Default, text).Get<bool>(0));
        Assert.Equal(expected, Load(ConversionMode.OldArrow, text).Get<bool>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("\"true\"")]
    [InlineData(QuotedText)]
    [InlineData("1.5")]
    [InlineData("null")]
    [InlineData(PrettyObject)]
    [InlineData("[]")]
    public void DefaultAndOldArrowBooleanRejectOtherJsonText(string text)
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, text).Get<bool>(0), Variant, typeof(bool));
        ConversionAssert.Fails(() => Load(ConversionMode.OldArrow, text).Get<bool>(0), Variant, typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("true", true)]
    [InlineData("1.5", true)]
    [InlineData("\"true\"", false)]
    [InlineData("false", false)]
    [InlineData("null", false)]
    [InlineData(PrettyObject, false)]
    [InlineData(ArrayWithUndefined, false)]
    public void OldJsonBooleanIsTrueWhenTheFirstCharacterIsOneOrT(string text, bool expected)
    {
        Assert.Equal(expected, Load(ConversionMode.OldJson, text).Get<bool>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersReadAnIntegralJsonNumberInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "123", "-42", "1.230000000000000e+02");

            Assert.Equal(123L, converter.Get<long>(0));
            Assert.Equal(123, converter.Get<int>(0));
            Assert.Equal((short)123, converter.Get<short>(0));
            Assert.Equal((byte)123, converter.Get<byte>(0));
            Assert.Equal(-42L, converter.Get<long>(1));
            Assert.Equal(-42, converter.Get<int>(1));
            Assert.Equal((short)-42, converter.Get<short>(1));
            Assert.Equal(123L, converter.Get<long>(2));
            Assert.Equal(123, converter.Get<int>(2));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1.5")]
    [InlineData(QuotedText)]
    [InlineData("\"123\"")]
    [InlineData("null")]
    [InlineData("true")]
    [InlineData(PrettyObject)]
    [InlineData("[\n  1\n]")]
    public void IntegersRejectAFractionAStringAndOtherJsonInEveryMode(string text)
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, text);

            ConversionAssert.Fails(() => converter.Get<long>(0), Variant, typeof(long));
            ConversionAssert.Fails(() => converter.Get<int>(0), Variant, typeof(int));
            ConversionAssert.Fails(() => converter.Get<short>(0), Variant, typeof(short));
            ConversionAssert.Fails(() => converter.Get<byte>(0), Variant, typeof(byte));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ByteReadsZeroTo255AndRejectsMinusOneAnd256InEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "-1", "0", "255", "256");

            ConversionAssert.Fails(() => converter.Get<byte>(0), Variant, typeof(byte));
            Assert.Equal((byte)0, converter.Get<byte>(1));
            Assert.Equal((byte)255, converter.Get<byte>(2));
            ConversionAssert.Fails(() => converter.Get<byte>(3), Variant, typeof(byte));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void Int16ReadsItsRangeAndRejectsOneBeyondEitherEndInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "-32769", "-32768", "32767", "32768");

            ConversionAssert.Fails(() => converter.Get<short>(0), Variant, typeof(short));
            Assert.Equal(short.MinValue, converter.Get<short>(1));
            Assert.Equal(short.MaxValue, converter.Get<short>(2));
            ConversionAssert.Fails(() => converter.Get<short>(3), Variant, typeof(short));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void Int32ReadsItsRangeAndRejectsOneBeyondEitherEndInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "-2147483649", "-2147483648", "2147483647", "2147483648");

            ConversionAssert.Fails(() => converter.Get<int>(0), Variant, typeof(int));
            Assert.Equal(int.MinValue, converter.Get<int>(1));
            Assert.Equal(int.MaxValue, converter.Get<int>(2));
            ConversionAssert.Fails(() => converter.Get<int>(3), Variant, typeof(int));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void Int64ReadsItsRangeAndRejectsOneBeyondEitherEndInEveryMode()
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, "-9223372036854775809", "-9223372036854775808", "9223372036854775807", "9223372036854775808");

            ConversionAssert.Fails(() => converter.Get<long>(0), Variant, typeof(long));
            Assert.Equal(long.MinValue, converter.Get<long>(1));
            Assert.Equal(long.MaxValue, converter.Get<long>(2));
            ConversionAssert.Fails(() => converter.Get<long>(3), Variant, typeof(long));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalReadsAJsonNumberInDefaultAndOldJsonMode()
    {
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson })
        {
            var converter = Load(mode, "1.5", "-0.25", "1.500000000000000e+00", "12345678901234567890.123456789");

            Assert.Equal(1.5m, converter.Get<decimal>(0));
            Assert.Equal(-0.25m, converter.Get<decimal>(1));
            Assert.Equal(1.5m, converter.Get<decimal>(2));
            Assert.Equal(12345678901234567890.123456789m, converter.Get<decimal>(3));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleAndFloatReadAJsonNumberInDefaultAndOldJsonMode()
    {
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson })
        {
            var converter = Load(mode, "1.5", "1.500000000000000e+00", "-2.5e-03", "123");

            Assert.Equal(1.5d, converter.Get<double>(0));
            Assert.Equal(1.5f, converter.Get<float>(0));
            Assert.Equal(1.5d, converter.Get<double>(1));
            Assert.Equal(1.5f, converter.Get<float>(1));
            Assert.Equal(-0.0025d, converter.Get<double>(2));
            Assert.Equal(-0.0025f, converter.Get<float>(2));
            Assert.Equal(123d, converter.Get<double>(3));
            Assert.Equal(123f, converter.Get<float>(3));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(QuotedText)]
    [InlineData("\"1.5\"")]
    [InlineData("null")]
    [InlineData("true")]
    [InlineData(PrettyObject)]
    [InlineData(ArrayWithUndefined)]
    public void DecimalDoubleAndFloatRejectAStringAndOtherJsonInEveryMode(string text)
    {
        foreach (var mode in Modes)
        {
            var converter = Load(mode, text);

            ConversionAssert.Fails(() => converter.Get<decimal>(0), Variant, typeof(decimal));
            ConversionAssert.Fails(() => converter.Get<double>(0), Variant, typeof(double));
            ConversionAssert.Fails(() => converter.Get<float>(0), Variant, typeof(float));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FloatRejectsAFiniteValueOutsideItsRangeInDefaultModeAndOldJsonReadsAnInfinity()
    {
        var standard = Load(ConversionMode.Default, "3.4028234663852886e+38", "3.5e+38", "-3.5e+38");
        Assert.Equal(float.MaxValue, standard.Get<float>(0));
        ConversionAssert.Fails(() => standard.Get<float>(1), Variant, typeof(float));
        ConversionAssert.Fails(() => standard.Get<float>(2), Variant, typeof(float));
        Assert.Equal(3.5e38d, standard.Get<double>(1));

        var json = Load(ConversionMode.OldJson, "3.4028234663852886e+38", "3.5e+38", "-3.5e+38");
        Assert.Equal(float.MaxValue, json.Get<float>(0));
        Assert.Equal(float.PositiveInfinity, json.Get<float>(1));
        Assert.Equal(float.NegativeInfinity, json.Get<float>(2));
    }

    internal static SemiStructuredColumnConverter Load(ConversionMode mode, params string?[] values) =>
        SemiStructuredColumnConverterTest.Load(SFDataType.VARIANT, mode, values);
}

[Collection(SemiStructuredColumnConverterCultureCollection.Name)]
[Trait("Category", "Unit")]
public sealed class VariantColumnConverterCultureTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowReadsNumbersAndDatesWithTheCurrentCultureUnderGerman()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            var arrow = VariantColumnConverterTest.Load(ConversionMode.OldArrow, "1.5", "1.500000000000000e+00", "3.5e+38", "abc");

            Assert.Equal(15m, arrow.Get<decimal>(0));
            Assert.Equal(15d, arrow.Get<double>(0));
            Assert.Equal(15f, arrow.Get<float>(0));
            ConversionAssert.Fails(() => arrow.Get<int>(0), "VARIANT", typeof(int));
            Assert.Equal(new DateTime(DateTime.Today.Year, 5, 1), arrow.Get<DateTime>(0));
            Assert.Equal(1.5m, arrow.Get<decimal>(1));
            Assert.Equal(1.5e15d, arrow.Get<double>(1));
            Assert.Equal(float.PositiveInfinity, arrow.Get<float>(2));
            ConversionAssert.Fails(() => arrow.Get<DateTime>(3), "VARIANT", typeof(DateTime));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowReadsNumbersAndDatesWithTheCurrentCultureUnderInvariant()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
            var arrow = VariantColumnConverterTest.Load(ConversionMode.OldArrow, "1.5", "1.500000000000000e+00", "3.5e+38", "\"abc\"");

            Assert.Equal(1.5m, arrow.Get<decimal>(0));
            Assert.Equal(1.5d, arrow.Get<double>(0));
            Assert.Equal(1.5f, arrow.Get<float>(0));
            Assert.Equal(new DateTime(DateTime.Today.Year, 1, 5), arrow.Get<DateTime>(0));
            Assert.Equal(1.5m, arrow.Get<decimal>(1));
            Assert.Equal(1.5d, arrow.Get<double>(1));
            Assert.Equal(float.PositiveInfinity, arrow.Get<float>(2));
            ConversionAssert.Fails(() => arrow.Get<DateTime>(3), "VARIANT", typeof(DateTime));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultAndOldJsonStayOnTheInvariantCultureUnderGerman()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson })
            {
                var converter = VariantColumnConverterTest.Load(mode, "1.5", "1,5");

                Assert.Equal(1.5m, converter.Get<decimal>(0));
                Assert.Equal(1.5d, converter.Get<double>(0));
                Assert.Equal(1.5f, converter.Get<float>(0));
                ConversionAssert.Fails(() => converter.Get<DateTime>(0), "VARIANT", typeof(DateTime));
                ConversionAssert.Fails(() => converter.Get<int>(1), "VARIANT", typeof(int));
            }
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }
}
