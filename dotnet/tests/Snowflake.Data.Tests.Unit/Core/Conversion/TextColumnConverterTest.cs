using System.Globalization;
using System.Text;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class TextColumnConverterTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueAndStringAreTheText()
    {
        var converter = Load(ConversionMode.Default, "żółw", string.Empty);

        Assert.Equal(typeof(string), converter.FieldType);
        Assert.Equal("żółw", Assert.IsType<string>(converter.GetValue(0)));
        Assert.Equal("żółw", converter.Get<string>(0));
        Assert.Equal(string.Empty, converter.Get<string>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsDbNullAndAStringReadIsNull()
    {
        var converter = Load(ConversionMode.Default, [null]);

        Assert.True(converter.IsNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultModeReportsNullAsAConversionError()
    {
        var converter = Load(ConversionMode.Default, [null]);

        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TEXT", typeof(char));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TEXT", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "TEXT", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<int>(0), "TEXT", typeof(int));
        ConversionAssert.FailsForNull(() => converter.Get<short>(0), "TEXT", typeof(short));
        ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "TEXT", typeof(byte));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "TEXT", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<double>(0), "TEXT", typeof(double));
        ConversionAssert.FailsForNull(() => converter.Get<float>(0), "TEXT", typeof(float));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TEXT", typeof(Guid));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TEXT", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "TEXT", typeof(TimeSpan));
        ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), "TEXT", typeof(char[]));
        ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), "TEXT", typeof(byte[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonNullReadsAreConversionErrors()
    {
        var converter = Load(ConversionMode.OldJson, [null]);

        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TEXT", typeof(char));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "TEXT", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<int>(0), "TEXT", typeof(int));
        ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "TEXT", typeof(byte));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TEXT", typeof(Guid));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "TEXT", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "TEXT", typeof(TimeSpan));
        ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), "TEXT", typeof(byte[]));
        ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), "TEXT", typeof(char[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNullCopiesAreEmptyAndOtherNullReadsAreConversionErrors()
    {
        var converter = Load(ConversionMode.OldArrow, [null]);

        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "TEXT", typeof(Guid));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "TEXT", typeof(char));
        Assert.Equal(0, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0, converter.GetChars(0, 0, null, 0, 0));
        Assert.Throws<ArgumentException>(() => converter.GetBytes(0, 1, new byte[1], 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharIsOneUtf16UnitInDefaultModeAndTheFirstUnitInOldMode()
    {
        var standard = Load(ConversionMode.Default, "x", "xyz", "😀", string.Empty);
        Assert.Equal('x', standard.Get<char>(0));
        ConversionAssert.Fails(() => standard.Get<char>(1), "TEXT", typeof(char));
        ConversionAssert.Fails(() => standard.Get<char>(2), "TEXT", typeof(char));
        ConversionAssert.Fails(() => standard.Get<char>(3), "TEXT", typeof(char));

        var old = Load(ConversionMode.OldJson, "xyz", "😀", string.Empty);
        Assert.Equal('x', old.Get<char>(0));
        Assert.Equal('\uD83D', old.Get<char>(1));
        ConversionAssert.Fails(() => old.Get<char>(2), "TEXT", typeof(char));
        ConversionAssert.Fails(() => Load(ConversionMode.OldArrow, string.Empty).Get<char>(0), "TEXT", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharsRejectAnOffsetPastTheEnd()
    {
        var converter = Load(ConversionMode.Default, "abc");
        var buffer = new char[2];

        Assert.Throws<ArgumentOutOfRangeException>(() => converter.GetChars(0, -1, buffer, 0, 2));
        Assert.Throws<ArgumentException>(() => converter.GetChars(0, (long)int.MaxValue + 1, buffer, 0, 2));
        Assert.Equal(3, converter.GetChars(0, long.MaxValue, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharsReportTheLengthForANullBufferAndCopyFromTheOffset()
    {
        var converter = Load(ConversionMode.Default, "abcdef");
        var buffer = new char[4];

        Assert.Equal(6, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(3, converter.GetChars(0, 2, buffer, 1, 3));
        Assert.Equal(['\0', 'c', 'd', 'e'], buffer);
        Assert.Equal(0, converter.GetChars(0, 6, buffer, 0, 4));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        var converter = Load(ConversionMode.Default, "abc");
        converter.Unbind();

        Assert.True(converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAreUtf8ExceptOldArrowWhichReplacesNonAsciiWithQuestionMarks()
    {
        const string Text = "zażółć";
        Assert.Equal(Encoding.UTF8.GetBytes(Text), ReadBytes(Load(ConversionMode.Default, Text), 0));
        Assert.Equal(Encoding.UTF8.GetBytes(Text), ReadBytes(Load(ConversionMode.OldJson, Text), 0));
        Assert.Equal(Encoding.ASCII.GetBytes(Text), ReadBytes(Load(ConversionMode.OldArrow, Text), 0));
        Assert.Equal(new byte[] { 0x3F, 0x3F }, ReadBytes(Load(ConversionMode.OldArrow, "😀"), 0));
        Assert.Equal(Encoding.UTF8.GetBytes("abc"), ReadBytes(Load(ConversionMode.OldArrow, "abc"), 0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("true", true)]
    [InlineData("TRUE", true)]
    [InlineData("t", true)]
    [InlineData(" yes ", true)]
    [InlineData("y", true)]
    [InlineData("on", true)]
    [InlineData("1", true)]
    [InlineData("false", false)]
    [InlineData("F", false)]
    [InlineData("no", false)]
    [InlineData("n", false)]
    [InlineData("off", false)]
    [InlineData("0", false)]
    public void DefaultBooleanAcceptsSnowflakeTokens(string text, bool expected)
    {
        Assert.Equal(expected, Load(ConversionMode.Default, text).Get<bool>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("")]
    [InlineData("   ")]
    [InlineData("abc")]
    [InlineData("1.5")]
    [InlineData("2.0")]
    [InlineData("123")]
    [InlineData("yes please")]
    [InlineData("00")]
    public void DefaultBooleanRejectsTextThatIsNotAToken(string text)
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, text).Get<bool>(0), "TEXT", typeof(bool));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonBooleanIsTheFirstCharacterAndOldArrowFollowsTheDefaultTokens()
    {
        Assert.True(Load(ConversionMode.OldJson, "true").Get<bool>(0));
        Assert.True(Load(ConversionMode.OldJson, "1.5").Get<bool>(0));
        Assert.True(Load(ConversionMode.OldJson, "T").Get<bool>(0));
        Assert.False(Load(ConversionMode.OldJson, "yes").Get<bool>(0));
        Assert.False(Load(ConversionMode.OldJson, "false").Get<bool>(0));
        Assert.False(Load(ConversionMode.OldJson, " abc").Get<bool>(0));
        ConversionAssert.Fails(() => Load(ConversionMode.OldJson, string.Empty).Get<bool>(0), "TEXT", typeof(bool));
        Assert.True(Load(ConversionMode.OldArrow, "true").Get<bool>(0));
        Assert.True(Load(ConversionMode.OldArrow, "yes").Get<bool>(0));
        ConversionAssert.Fails(() => Load(ConversionMode.OldArrow, string.Empty).Get<bool>(0), "TEXT", typeof(bool));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultIntegersAcceptAnExactIntegerAndRejectTheRest()
    {
        var converter = Load(ConversionMode.Default, "123", " 123 ", "+5", "2.0", "1e3", "1e15", "-0", "1.5", "", "3000000000", "256");

        Assert.Equal(123, converter.Get<int>(0));
        Assert.Equal((short)123, converter.Get<short>(0));
        Assert.Equal(123L, converter.Get<long>(0));
        Assert.Equal((byte)123, converter.Get<byte>(0));
        Assert.Equal(123, converter.Get<int>(1));
        Assert.Equal(5, converter.Get<int>(2));
        Assert.Equal((byte)5, converter.Get<byte>(2));
        Assert.Equal(2, converter.Get<int>(3));
        Assert.Equal((byte)2, converter.Get<byte>(3));
        Assert.Equal(1000, converter.Get<int>(4));
        Assert.Equal(1000000000000000L, converter.Get<long>(5));
        Assert.Equal(0, converter.Get<int>(6));
        ConversionAssert.Fails(() => converter.Get<int>(7), "TEXT", typeof(int));
        Assert.IsType<FormatException>(ConversionAssert.Fails(() => converter.Get<long>(8), "TEXT", typeof(long)).InnerException);
        Assert.IsType<FormatException>(ConversionAssert.Fails(() => converter.Get<byte>(8), "TEXT", typeof(byte)).InnerException);
        ConversionAssert.Fails(() => converter.Get<int>(9), "TEXT", typeof(int));
        Assert.Equal(3000000000L, converter.Get<long>(9));
        ConversionAssert.Fails(() => converter.Get<byte>(10), "TEXT", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<int>(5), "TEXT", typeof(int));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultIntegersRejectAFractionTheDecimalParseWouldRound()
    {
        var converter = Load(ConversionMode.Default, "1e-30", "1.0000000000000000000000000000001", "0e-30", "1.00000000000000000000000000000", "100e-2", "1.5e1");

        ConversionAssert.Fails(() => converter.Get<long>(0), "TEXT", typeof(long));
        ConversionAssert.Fails(() => converter.Get<long>(1), "TEXT", typeof(long));
        Assert.Equal(0L, converter.Get<long>(2));
        Assert.Equal(1L, converter.Get<long>(3));
        Assert.Equal(1L, converter.Get<long>(4));
        Assert.Equal(15L, converter.Get<long>(5));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersReadDigitsAndEmptyTextAsZeroAndOtherTextFollowsTheDefault()
    {
        var converter = Load(ConversionMode.OldJson, "123", "-42", "", "-0", " 123 ", "+5", "2.0", "1e3", "3000000000", "256", "-1", int.MinValue.ToString(CultureInfo.InvariantCulture));

        Assert.Equal(123, converter.Get<int>(0));
        Assert.Equal((short)-42, converter.Get<short>(1));
        Assert.Equal(0, converter.Get<int>(2));
        Assert.Equal((byte)0, converter.Get<byte>(2));
        Assert.Equal((short)0, converter.Get<short>(2));
        Assert.Equal(0L, converter.Get<long>(2));
        Assert.Equal(0, converter.Get<int>(3));
        Assert.Equal(123, converter.Get<int>(4));
        Assert.Equal(5, converter.Get<int>(5));
        Assert.Equal(2, converter.Get<int>(6));
        Assert.Equal(1000, converter.Get<int>(7));
        ConversionAssert.Fails(() => converter.Get<int>(8), "TEXT", typeof(int));
        Assert.Equal(3000000000L, converter.Get<long>(8));
        ConversionAssert.Fails(() => converter.Get<byte>(9), "TEXT", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<byte>(10), "TEXT", typeof(byte));
        Assert.Equal(int.MinValue, converter.Get<int>(11));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowIntegersUseConvertAndOtherTextFollowsTheDefault()
    {
        var converter = Load(ConversionMode.OldArrow, " 123 ", "+5", "", "2.0", "255", "3000000000");

        Assert.Equal(123, converter.Get<int>(0));
        Assert.Equal((short)123, converter.Get<short>(0));
        Assert.Equal(5L, converter.Get<long>(1));
        ConversionAssert.Fails(() => converter.Get<int>(2), "TEXT", typeof(int));
        Assert.Equal(2, converter.Get<int>(3));
        ConversionAssert.Fails(() => converter.Get<int>(5), "TEXT", typeof(int));
        Assert.Equal((byte)255, converter.Get<byte>(4));
        ConversionAssert.Fails(() => converter.Get<byte>(2), "TEXT", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegerTextWithATrailingNonDigitIsAConversionError()
    {
        ConversionAssert.Fails(() => Load(ConversionMode.OldJson, "3000000000x").Get<int>(0), "TEXT", typeof(int));
        ConversionAssert.Fails(() => Load(ConversionMode.OldJson, "12x").Get<int>(0), "TEXT", typeof(int));
        Assert.Equal(long.MinValue, Load(ConversionMode.OldJson, long.MinValue.ToString(CultureInfo.InvariantCulture)).Get<long>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalParsesInDefaultModeAndFollowsEachOldShape()
    {
        var standard = Load(ConversionMode.Default, "1.5", " 1.5 ", "+5", "1e3", "2.0", "", "1,234");
        Assert.Equal(1.5m, standard.Get<decimal>(0));
        Assert.Equal(1.5m, standard.Get<decimal>(1));
        Assert.Equal(5m, standard.Get<decimal>(2));
        Assert.Equal(1000m, standard.Get<decimal>(3));
        Assert.Equal(2.0m, standard.Get<decimal>(4));
        Assert.IsType<FormatException>(ConversionAssert.Fails(() => standard.Get<decimal>(5), "TEXT", typeof(decimal)).InnerException);
        Assert.IsType<FormatException>(ConversionAssert.Fails(() => standard.Get<decimal>(6), "TEXT", typeof(decimal)).InnerException);

        var json = Load(ConversionMode.OldJson, "1.5", "2.0", "", " 1.5 ", "+5", "1e3", "0.00000000000000000000000000001", "1.-0", "1.-");
        Assert.Equal(1.5m, json.Get<decimal>(0));
        Assert.Equal(2.0m, json.Get<decimal>(1));
        Assert.Equal(0m, json.Get<decimal>(2));
        Assert.Equal(1.5m, json.Get<decimal>(3));
        Assert.Equal(5m, json.Get<decimal>(4));
        Assert.Equal(1000m, json.Get<decimal>(5));
        Assert.Equal(0.00000000000000000000000000001m, json.Get<decimal>(6));
        ConversionAssert.Fails(() => json.Get<decimal>(7), "TEXT", typeof(decimal));
        ConversionAssert.Fails(() => json.Get<decimal>(8), "TEXT", typeof(decimal));

        var arrow = Load(ConversionMode.OldArrow, "1.5", " 1.5 ", "+5", "", "1e3");
        Assert.Equal(1.5m, arrow.Get<decimal>(0));
        Assert.Equal(Convert.ToDecimal(" 1.5 ", CultureInfo.CurrentCulture), arrow.Get<decimal>(1));
        Assert.Equal(5m, arrow.Get<decimal>(2));
        ConversionAssert.Fails(() => arrow.Get<decimal>(3), "TEXT", typeof(decimal));
        Assert.Equal(1000m, arrow.Get<decimal>(4));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultDoubleRejectsThousandsSeparatorsAndOldModesAcceptThem()
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, "1,234").Get<double>(0), "TEXT", typeof(double));
        ConversionAssert.Fails(() => Load(ConversionMode.Default, "1,5").Get<double>(0), "TEXT", typeof(double));
        Assert.Equal(1234d, Load(ConversionMode.OldJson, "1,234").Get<double>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleAndFloatAgreeOnFiniteValuesAndNegativeZero()
    {
        var runtimeDouble = double.Parse("-0", CultureInfo.InvariantCulture);
        var runtimeSingle = float.Parse("-0", CultureInfo.InvariantCulture);
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow })
        {
            var converter = Load(mode, "-0", "1e40", "0.1", "");
            var expectedDouble = mode == ConversionMode.Default ? -0.0d : runtimeDouble;
            var expectedSingle = mode == ConversionMode.Default ? -0.0f : runtimeSingle;
            Assert.Equal(BitConverter.GetBytes(expectedDouble), BitConverter.GetBytes(converter.Get<double>(0)));
            Assert.Equal(BitConverter.GetBytes(expectedSingle), BitConverter.GetBytes(converter.Get<float>(0)));
            Assert.Equal(1e40d, converter.Get<double>(1));
            Assert.Equal(0.1d, converter.Get<double>(2));
            ConversionAssert.Fails(() => converter.Get<double>(3), "TEXT", typeof(double));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("-0")]
    [InlineData("-0.0")]
    [InlineData("  -0  ")]
    [InlineData("-0e5")]
    [InlineData("-1e-400")]
    public void DefaultReadsNegativeZeroTextAsNegativeZero(string text)
    {
        var converter = Load(ConversionMode.Default, text, "0");

        Assert.Equal(BitConverter.GetBytes(-0.0d), BitConverter.GetBytes(converter.Get<double>(0)));
        Assert.Equal(BitConverter.GetBytes(-0.0f), BitConverter.GetBytes(converter.Get<float>(0)));
        Assert.Equal(BitConverter.GetBytes(0.0d), BitConverter.GetBytes(converter.Get<double>(1)));
        Assert.Equal(BitConverter.GetBytes(0.0f), BitConverter.GetBytes(converter.Get<float>(1)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultFloatRejectsAFiniteValueOutsideTheFloatRange()
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, "1e40").Get<float>(0), "TEXT", typeof(float));
        ConversionAssert.Fails(() => Load(ConversionMode.Default, "-1e40").Get<float>(0), "TEXT", typeof(float));
        Assert.Equal(float.PositiveInfinity, Load(ConversionMode.OldJson, "1e40").Get<float>(0));
        Assert.Equal(float.PositiveInfinity, Load(ConversionMode.OldArrow, "1e40").Get<float>(0));
        Assert.Equal(float.NegativeInfinity, Load(ConversionMode.OldJson, "-1e40").Get<float>(0));
        Assert.Equal(float.NegativeInfinity, Load(ConversionMode.OldArrow, "-1e40").Get<float>(0));
        Assert.True(float.IsNaN(Load(ConversionMode.Default, "NaN").Get<float>(0)));
        Assert.True(float.IsPositiveInfinity(Load(ConversionMode.Default, "Infinity").Get<float>(0)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidParsesTheSameTextInEveryMode()
    {
        var guid = Guid.Parse("4b7e2c0e-8f3a-4d55-9b1e-2a6c7d8e9f01");
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow })
        {
            var converter = Load(mode, guid.ToString("D"), "not-a-guid");
            Assert.Equal(guid, converter.Get<Guid>(0));
            ConversionAssert.Fails(() => converter.Get<Guid>(1), "TEXT", typeof(Guid));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("2024-01-02", 2024, 1, 2, 0, 0, 0, 0, false)]
    [InlineData("2024-01-02 03:04:05", 2024, 1, 2, 3, 4, 5, 0, false)]
    [InlineData("  2024-01-02  ", 2024, 1, 2, 0, 0, 0, 0, false)]
    [InlineData("2024-01-02T03:04:05", 2024, 1, 2, 3, 4, 5, 0, false)]
    [InlineData("2024-01-02T03:04:05.1", 2024, 1, 2, 3, 4, 5, 1000000, false)]
    [InlineData("2024-01-02T03:04:05.123456789Z", 2024, 1, 2, 3, 4, 5, 1234567, true)]
    [InlineData("2024-01-02T03:04:05+05:30", 2024, 1, 1, 21, 34, 5, 0, true)]
    [InlineData("2024-02-29", 2024, 2, 29, 0, 0, 0, 0, false)]
    public void DefaultDateTimeAcceptsIsoText(string text, int year, int month, int day, int hour, int minute, int second, int ticks, bool utc)
    {
        var expected = new DateTime(year, month, day, hour, minute, second, utc ? DateTimeKind.Utc : DateTimeKind.Unspecified).AddTicks(ticks);
        var actual = Load(ConversionMode.Default, text).Get<DateTime>(0);

        Assert.Equal(expected, actual);
        Assert.Equal(expected.Kind, actual.Kind);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1.5")]
    [InlineData("01:02:03")]
    [InlineData("")]
    [InlineData("abc")]
    [InlineData("2024-01-02t03:04:05")]
    [InlineData("2024/01/02")]
    [InlineData("2023-02-29")]
    [InlineData("2024-01-02T24:00:00")]
    [InlineData("2024-01-02T03:04:05.1234567890")]
    [InlineData("2024-01-02T03:04:05z")]
    public void DefaultDateTimeRejectsTextOutsideIso(string text)
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, text).Get<DateTime>(0), "TEXT", typeof(DateTime));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDateTimeFollowsTheDefaultAndOldArrowParsesLikeDateTimeParse()
    {
        AssertSameInstant(new DateTime(2024, 1, 2, 3, 4, 5), Load(ConversionMode.OldJson, "2024-01-02 03:04:05").Get<DateTime>(0));
        ConversionAssert.Fails(() => Load(ConversionMode.OldJson, "1.5").Get<DateTime>(0), "TEXT", typeof(DateTime));

        var arrow = Load(ConversionMode.OldArrow, "2024-01-02T03:04:05Z", "1.5", "abc");
        AssertSameInstant(DateTime.Parse("2024-01-02T03:04:05Z", CultureInfo.CurrentCulture), arrow.Get<DateTime>(0));
        AssertSameInstant(DateTime.Parse("1.5", CultureInfo.CurrentCulture), arrow.Get<DateTime>(1));
        ConversionAssert.Fails(() => arrow.Get<DateTime>(2), "TEXT", typeof(DateTime));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("01:02:03", 1, 2, 3, 0)]
    [InlineData(" 01:02:03 ", 1, 2, 3, 0)]
    [InlineData("01:02:03.1", 1, 2, 3, 1000000)]
    [InlineData("01:02:03.123456789", 1, 2, 3, 1234567)]
    [InlineData("00:00:00", 0, 0, 0, 0)]
    [InlineData("23:59:59", 23, 59, 59, 0)]
    public void DefaultTimeSpanParsesATimeOfDay(string text, int hour, int minute, int second, int ticks)
    {
        var expected = new TimeSpan(hour, minute, second).Add(TimeSpan.FromTicks(ticks));

        Assert.Equal(expected, Load(ConversionMode.Default, text).Get<TimeSpan>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("")]
    [InlineData("abc")]
    [InlineData("1:02:03")]
    [InlineData("24:00:00")]
    [InlineData("01:02")]
    [InlineData("01:02:03Z")]
    public void DefaultTimeSpanRejectsTextThatIsNotATimeOfDay(string text)
    {
        ConversionAssert.Fails(() => Load(ConversionMode.Default, text).Get<TimeSpan>(0), "TEXT", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldTimeSpanFollowsTheDefaultForBothShapes()
    {
        Assert.Equal(new TimeSpan(1, 2, 3), Load(ConversionMode.OldJson, "01:02:03").Get<TimeSpan>(0));
        Assert.Equal(new TimeSpan(1, 2, 3), Load(ConversionMode.OldArrow, "01:02:03").Get<TimeSpan>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnArrowTypeSfCoreDoesNotSendForTextIsAnInternalError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Load(ConversionMode.Default, "x").Bind(UnitBatches.Int64(1)));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static void AssertSameInstant(DateTime expected, DateTime actual)
    {
        Assert.Equal(expected, actual);
        Assert.Equal(expected.Kind, actual.Kind);
    }

    private static TextColumnConverter Load(ConversionMode mode, params string?[] values)
    {
        var options = mode switch
        {
            ConversionMode.Default => ConversionOptions.Default,
            ConversionMode.OldJson => new ConversionOptions(true, ResultShape.Json),
            ConversionMode.OldArrow => new ConversionOptions(true, ResultShape.Arrow),
            _ => throw new ArgumentOutOfRangeException(nameof(mode), mode, null),
        };
        var converter = new TextColumnConverter(options);
        converter.Bind(UnitBatches.Strings(values));
        return converter;
    }

    private static byte[] ReadBytes(TextColumnConverter converter, int row)
    {
        var length = (int)converter.GetBytes(row, 0, null, 0, 0);
        var buffer = new byte[length];
        Assert.Equal(length, (int)converter.GetBytes(row, 0, buffer, 0, buffer.Length));
        return buffer;
    }
}

[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class TextColumnConverterCultureCollection
{
    public const string Name = "TextColumnConverterCulture";
}

[Collection(TextColumnConverterCultureCollection.Name)]
[Trait("Category", "Unit")]
public sealed class TextColumnConverterCultureTest : IDisposable
{
    private readonly CultureInfo _original = CultureInfo.CurrentCulture;

    public TextColumnConverterCultureTest() => CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");

    public void Dispose() => CultureInfo.CurrentCulture = _original;

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultModeStaysOnTheInvariantCulture()
    {
        var converter = new TextColumnConverter(ConversionOptions.Default);
        converter.Bind(UnitBatches.Strings("1.25", "1e3", "2024-01-02 03:04:05"));

        Assert.Equal(1.25m, converter.Get<decimal>(0));
        Assert.Equal(1.25d, converter.Get<double>(0));
        Assert.Equal(1.25f, converter.Get<float>(0));
        Assert.Equal(1000m, converter.Get<decimal>(1));
        Assert.Equal(new DateTime(2024, 1, 2, 3, 4, 5, DateTimeKind.Unspecified), converter.Get<DateTime>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowUsesTheCurrentCultureAndOldJsonStaysInvariant()
    {
        var arrow = new TextColumnConverter(new ConversionOptions(true, ResultShape.Arrow));
        arrow.Bind(UnitBatches.Strings("1.5", "123"));
        Assert.Equal(Convert.ToDecimal("1.5", CultureInfo.CurrentCulture), arrow.Get<decimal>(0));
        Assert.Equal(Convert.ToDouble("1.5", CultureInfo.CurrentCulture), arrow.Get<double>(0));
        Assert.Equal(123, arrow.Get<int>(1));

        var json = new TextColumnConverter(new ConversionOptions(true, ResultShape.Json));
        json.Bind(UnitBatches.Strings("1.25"));
        Assert.Equal(1.25m, json.Get<decimal>(0));
        Assert.Equal(1.25d, json.Get<double>(0));
    }
}
