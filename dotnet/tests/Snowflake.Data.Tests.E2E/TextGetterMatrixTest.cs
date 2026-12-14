extern alias OldDriver;
using System.Data;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class TextGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredTypeRead = 270062;
    private const string GuidText = "f47ac10b-58cc-4372-a567-0e02b2c3d479";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected TextGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    [SnowflakeFact]
    public async Task MetadataIsTextAsync()
    {
        await OnRowAsync("'abc'::TEXT AS VAL", reader =>
        {
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("TEXT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task UuidAndIpAddressArriveAsTextAsync()
    {
        await OnRowAsync($"'{GuidText}'::UUID AS ID, '192.168.1.1'::IPADDRESS AS ADDR", reader =>
        {
            Assert.Equal("TEXT", reader.GetDataTypeName(0));
            Assert.Equal("TEXT", reader.GetDataTypeName(1));
            Assert.Equal(GuidText, reader.GetString(0));
            Assert.Equal("192.168.1.1", reader.GetString(1));
            Assert.Equal(Guid.Parse(GuidText), reader.GetGuid(0));

            if (BehaviorDifference.NewDriverOnly("BD#text-get-boolean-tokens") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(1)).ErrorCode);
                return;
            }

            if (!ResultFormatLane.IsJson)
            {
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(1));
                return;
            }

            Assert.False(reader.GetBoolean(0));
            Assert.True(reader.GetBoolean(1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetStringIsTheTextAsync()
    {
        var expected = new string?[]
        {
            string.Empty, "abc", " 123 ", "+5", "123", "1.5", "true", "2024-01-02 03:04:05", "zażółć", "a😀b", GuidText, null,
        };
        await OnRowAsync(
            "'', 'abc', ' 123 ', '+5', '123', '1.5', 'true', '2024-01-02 03:04:05', 'zażółć', 'a😀b', '" + GuidText + "', NULL::VARCHAR",
            reader =>
            {
                for (var i = 0; i < expected.Length; i++)
                {
                    if (expected[i] is null)
                    {
                        Assert.True(reader.IsDBNull(i));
                        Assert.Same(DBNull.Value, reader.GetValue(i));
                        Assert.Null(reader.GetString(i));
                        Assert.Equal(string.Empty, reader.GetTextReader(i).ReadToEnd());
                        continue;
                    }

                    Assert.Equal(expected[i], Assert.IsType<string>(reader.GetValue(i)));
                    Assert.Equal(expected[i], reader.GetString(i));
                    Assert.Equal(expected[i], reader.GetTextReader(i).ReadToEnd());
                    Assert.Equal(expected[i], reader.GetFieldValue<string>(i));
                    Assert.Equal(expected[i], Assert.IsType<string>(reader.GetFieldValue<object>(i)));
                }

                Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(1));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task LongTextIsSixHundredCharactersAsync()
    {
        var expected = new string('a', 600);
        await OnRowAsync("RPAD('a', 600, 'a')", reader =>
        {
            Assert.Equal(expected, reader.GetString(0));
            GetterMatrix.AssertChars(reader, 0, expected);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharsAreTheTextAsync()
    {
        var expected = new[] { string.Empty, "abc", "zażółć", "a😀b" };
        await OnRowAsync("'', 'abc', 'zażółć', 'a😀b'", reader =>
        {
            for (var i = 0; i < expected.Length; i++)
                GetterMatrix.AssertChars(reader, i, expected[i]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBytesAreUtf8ExceptOldArrowAsync()
    {
        var texts = new[] { string.Empty, "abc", "zażółć", "a😀b" };
        await OnRowAsync("'', 'abc', 'zażółć', 'a😀b'", reader =>
        {
            for (var i = 0; i < texts.Length; i++)
            {
                var text = texts[i];
                if (text.Any(static unit => unit > '\u007f')
                    && BehaviorDifference.NewDriverOnly("BD#text-get-bytes-utf8")
                    && !OldConversionsFlag.IsEnabled)
                {
                    GetterMatrix.AssertBytes(reader, i, Encoding.UTF8.GetBytes(text));
                    continue;
                }

                var bytes = !ResultFormatLane.IsJson && text.Any(static unit => unit > '\u007f')
                    ? Encoding.ASCII.GetBytes(text)
                    : Encoding.UTF8.GetBytes(text);
                GetterMatrix.AssertBytes(reader, i, bytes);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharOfOneUtf16UnitAsync()
    {
        await OnRowAsync("'a', '1', 'Z'", reader =>
        {
            Assert.Equal('a', reader.GetChar(0));
            Assert.Equal('1', reader.GetChar(1));
            Assert.Equal('Z', reader.GetChar(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharOfLongerTextIsTheFirstUnitOnlyInOldModeAsync()
    {
        await OnRowAsync("'abc', 'zażółć', 'a😀b', '😀'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-get-char-one-unit") && !OldConversionsFlag.IsEnabled)
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(1)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(2)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(3)).ErrorCode);
                return;
            }

            Assert.Equal('a', reader.GetChar(0));
            Assert.Equal('z', reader.GetChar(1));
            Assert.Equal('a', reader.GetChar(2));
            Assert.Equal('\uD83D', reader.GetChar(3));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharOnEmptyTextFailsAsync()
    {
        await OnRowAsync("''", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(IndexOutOfRangeException), typeof(IndexOutOfRangeException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBooleanFollowsTokensInDefaultModeAndTheOldShapeOtherwiseAsync()
    {
        var cases = new (string Text, string Outcome, bool OldJson, bool SameAsJson)[]
        {
            ("true", "true", true, true),
            ("TRUE", "true", true, true),
            ("T", "true", true, true),
            ("1", "true", true, true),
            ("false", "false", false, true),
            ("0", "false", false, true),
            ("no", "false", false, true),
            ("off", "false", false, true),
            ("yes", "true", false, false),
            ("y", "true", false, false),
            ("on", "true", false, false),
            ("  true  ", "true", false, false),
            ("1.5", "fail", true, false),
            ("123", "fail", true, false),
            ("2.0", "fail", false, false),
            ("abc", "fail", false, false),
            ("   ", "fail", false, false),
            ("00", "fail", false, false),
            ("yes please", "fail", false, false),
        };
        var sql = string.Join(", ", cases.Select(static item => "'" + item.Text + "'"));
        await OnRowAsync(sql, reader =>
        {
            for (var i = 0; i < cases.Length; i++)
            {
                var item = cases[i];
                var ordinal = i;
                var newDriver = item.SameAsJson
                    ? BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats")
                    : BehaviorDifference.NewDriverOnly("BD#text-get-boolean-tokens");
                if (newDriver && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
                {
                    AssertBoolean(item.Outcome);
                    continue;
                }

                if (!ResultFormatLane.IsJson)
                {
                    Assert.Throws<InvalidCastException>(() => reader.GetBoolean(ordinal));
                    continue;
                }

                Assert.Equal(item.OldJson, reader.GetBoolean(ordinal));
                continue;

                void AssertBoolean(string outcome)
                {
                    if (outcome == "fail")
                    {
                        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(ordinal)).ErrorCode);
                        return;
                    }

                    Assert.Equal(outcome == "true", reader.GetBoolean(ordinal));
                }
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBooleanOnEmptyTextFailsAsync()
    {
        await OnRowAsync("''", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(IndexOutOfRangeException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task IntegralGettersParsePlainIntegersAsync()
    {
        await OnRowAsync("'123', '255', '256', '1', '-42', '0', '-0'", reader =>
        {
            AssertIntegral(reader, 0, 123);
            AssertIntegral(reader, 1, 255);
            AssertIntegral(reader, 2, 256);
            AssertIntegral(reader, 3, 1);
            AssertIntegral(reader, 4, -42);
            AssertIntegral(reader, 5, 0);
            AssertIntegral(reader, 6, 0);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task WhitespaceAndALeadingPlusParseWhereArrowAlreadyParsedThemAsync()
    {
        await OnRowAsync("' 123 ', '+5', ' 1.5 '", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                AssertIntegralAndDecimal(reader, 0, 123);
                AssertIntegralAndDecimal(reader, 1, 5);
                Assert.Equal(1.5m, reader.GetDecimal(2));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<FormatException>(() => reader.GetInt32(0));
                Assert.Throws<FormatException>(() => reader.GetInt32(1));
                Assert.Throws<FormatException>(() => reader.GetDecimal(2));
                return;
            }

            AssertIntegralAndDecimal(reader, 0, 123);
            AssertIntegralAndDecimal(reader, 1, 5);
            Assert.Equal(1.5m, reader.GetDecimal(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ExactIntegersParseInDefaultModeAsync()
    {
        await OnRowAsync("'2.0', '1e3', '1e15', '0.0', '10e-1'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-integer-getters-exact-or-fail"))
            {
                AssertIntegral(reader, 0, 2);
                Assert.Equal((byte)2, reader.GetByte(0));
                AssertIntegral(reader, 1, 1000);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetByte(1)).ErrorCode);
                Assert.Equal(1_000_000_000_000_000L, reader.GetInt64(2));
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt32(2)).ErrorCode);
                AssertIntegral(reader, 3, 0);
                Assert.Equal((byte)0, reader.GetByte(3));
                AssertIntegral(reader, 4, 1);
                Assert.Equal((byte)1, reader.GetByte(4));
                return;
            }

            for (var i = 0; i < 5; i++)
                Assert.Throws<FormatException>(() => reader.GetInt32(i));

            if (ResultFormatLane.IsJson)
                Assert.Throws<FormatException>(() => reader.GetByte(0));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("'abc'")]
    [InlineData("'1.5'")]
    [InlineData("'true'")]
    [InlineData("'   '")]
    public async Task NonIntegralTextFailsIntegerGettersAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetInt32OnOverflowFailsAndGetInt64SucceedsAsync()
    {
        await OnRowAsync("'3000000000'", reader =>
        {
            Assert.Equal(3000000000L, reader.GetInt64(0));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(OverflowException), typeof(OverflowException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(OverflowException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetByteParsesWhereJsonAlreadyParsedAsync()
    {
        await OnRowAsync("'0', '1', '255', '123', '-0'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                Assert.Equal((byte)0, reader.GetByte(0));
                Assert.Equal((byte)1, reader.GetByte(1));
                Assert.Equal((byte)255, reader.GetByte(2));
                Assert.Equal((byte)123, reader.GetByte(3));
                Assert.Equal((byte)0, reader.GetByte(4));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Equal((byte)0, reader.GetByte(0));
                Assert.Equal((byte)1, reader.GetByte(1));
                Assert.Equal((byte)255, reader.GetByte(2));
                Assert.Equal((byte)123, reader.GetByte(3));
                Assert.Equal((byte)0, reader.GetByte(4));
                return;
            }

            Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
            Assert.Throws<InvalidCastException>(() => reader.GetByte(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetByteOfTextBothOldShapesRejectAsync()
    {
        await OnRowAsync("'+5', ' 5 ', '2.0'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-integer-getters-exact-or-fail"))
            {
                Assert.Equal((byte)5, reader.GetByte(0));
                Assert.Equal((byte)5, reader.GetByte(1));
                Assert.Equal((byte)2, reader.GetByte(2));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<FormatException>(() => reader.GetByte(0));
                Assert.Throws<FormatException>(() => reader.GetByte(1));
                Assert.Throws<FormatException>(() => reader.GetByte(2));
                return;
            }

            Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
            Assert.Throws<InvalidCastException>(() => reader.GetByte(1));
            Assert.Throws<InvalidCastException>(() => reader.GetByte(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task EmptyTextIsNotZeroAsync()
    {
        await OnRowAsync("''", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-empty-number-is-not-zero") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetByte(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt16(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt32(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt64(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetDecimal(0)).ErrorCode);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Equal((byte)0, reader.GetByte(0));
                Assert.Equal((short)0, reader.GetInt16(0));
                Assert.Equal(0, reader.GetInt32(0));
                Assert.Equal(0L, reader.GetInt64(0));
                Assert.Equal(0m, reader.GetDecimal(0));
                return;
            }

            Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
            Assert.Throws<FormatException>(() => reader.GetInt32(0));
            Assert.Throws<FormatException>(() => reader.GetInt64(0));
            Assert.Throws<FormatException>(() => reader.GetDecimal(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetByteOnOverflowFailsAsync()
    {
        await OnRowAsync("'256', '-1'", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(1), typeof(OverflowException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task FractionalGettersAgreeAsync()
    {
        await OnRowAsync("'1.5', '123', '2.0', '0.1'", reader =>
        {
            Assert.Equal(1.5m, reader.GetDecimal(0));
            Assert.Equal(1.5d, reader.GetDouble(0));
            Assert.Equal(1.5f, reader.GetFloat(0));
            Assert.Equal(123m, reader.GetDecimal(1));
            Assert.Equal(2.0m, reader.GetDecimal(2));
            Assert.Equal(0.1m, reader.GetDecimal(3));
            Assert.Equal(float.Parse("0.1", CultureInfo.InvariantCulture), reader.GetFloat(3));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task DecimalExponentsParseInDefaultModeAsync()
    {
        await OnRowAsync("'1e3', '1e15'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-decimal-parse"))
            {
                Assert.Equal(1000m, reader.GetDecimal(0));
                Assert.Equal(1_000_000_000_000_000m, reader.GetDecimal(1));
                return;
            }

            Assert.Throws<FormatException>(() => reader.GetDecimal(0));
            Assert.Throws<FormatException>(() => reader.GetDecimal(1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task DoubleAndFloatAgreeOnFiniteTextAsync()
    {
        var texts = new[] { "1.5", "123", "1e3", " 123 ", "+5", "1e40" };
        await OnRowAsync("'1.5', '123', '1e3', ' 123 ', '+5', '1e40'", reader =>
        {
            for (var i = 0; i < texts.Length; i++)
            {
                var expected = double.Parse(texts[i], NumberStyles.Float, CultureInfo.InvariantCulture);
                Assert.Equal(expected, reader.GetDouble(i));
                if (texts[i] == "1e40")
                    continue;

                Assert.Equal((float)expected, reader.GetFloat(i));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NegativeZeroStaysNegativeAsync()
    {
        await OnRowAsync("'-0', '-0.0'", reader =>
        {
            var everyFramework = BehaviorDifference.NewDriverOnly("BD#text-negative-zero-keeps-sign") && !OldConversionsFlag.IsEnabled;
            var expectedDouble = everyFramework ? -0.0d : double.Parse("-0", CultureInfo.InvariantCulture);
            var expectedSingle = everyFramework ? -0.0f : float.Parse("-0", CultureInfo.InvariantCulture);
            Assert.Equal(BitConverter.GetBytes(expectedDouble), BitConverter.GetBytes(reader.GetDouble(0)));
            Assert.Equal(BitConverter.GetBytes(expectedSingle), BitConverter.GetBytes(reader.GetFloat(0)));
            Assert.Equal(BitConverter.GetBytes(expectedDouble), BitConverter.GetBytes(reader.GetDouble(1)));
            Assert.Equal(BitConverter.GetBytes(expectedSingle), BitConverter.GetBytes(reader.GetFloat(1)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task EmptyTextFailsDoubleAndFloatAsync()
    {
        await OnRowAsync("''", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task AFiniteValueOutsideTheFloatRangeFailsInDefaultModeAsync()
    {
        await OnRowAsync("'1e40'", reader =>
        {
            Assert.Equal(double.Parse("1e40", CultureInfo.InvariantCulture), reader.GetDouble(0));
            if (BehaviorDifference.NewDriverOnly("BD#text-get-float-finite-or-fail") && !OldConversionsFlag.IsEnabled)
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetFloat(0)).ErrorCode);
                return;
            }

            Assert.True(float.IsPositiveInfinity(reader.GetFloat(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetGuidParsesAsync()
    {
        await OnRowAsync("'" + GuidText + "'", reader =>
        {
            Assert.Equal(Guid.Parse(GuidText), reader.GetGuid(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetGuidOnPlainTextFailsAsync()
    {
        await OnRowAsync("'abc'", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task IsoDatesThatMatchArrowParseInDefaultModeAsync()
    {
        var texts = new[]
        {
            "2024-01-02",
            "2024-01-02 03:04:05",
            "2024-01-02T03:04:05",
            "2024-01-02T03:04:05.1",
            "  2024-01-02  ",
            "2024-02-29",
        };
        await OnRowAsync(
            "'2024-01-02', '2024-01-02 03:04:05', '2024-01-02T03:04:05', '2024-01-02T03:04:05.1', '  2024-01-02  ', '2024-02-29'",
            reader =>
            {
                if (BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
                {
                    AssertIso(reader, 0, 2024, 1, 2, 0, 0, 0, 0, false);
                    AssertIso(reader, 1, 2024, 1, 2, 3, 4, 5, 0, false);
                    AssertIso(reader, 2, 2024, 1, 2, 3, 4, 5, 0, false);
                    AssertIso(reader, 3, 2024, 1, 2, 3, 4, 5, 1_000_000, false);
                    AssertIso(reader, 4, 2024, 1, 2, 0, 0, 0, 0, false);
                    AssertIso(reader, 5, 2024, 2, 29, 0, 0, 0, 0, false);
                    return;
                }

                for (var i = 0; i < texts.Length; i++)
                {
                    if (ResultFormatLane.IsJson)
                        GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(i), InvalidDataConversion);
                    else
                        AssertInstant(DateTime.Parse(texts[i], CultureInfo.CurrentCulture), reader.GetDateTime(i));
                }
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task DatesOutsideIsoFailInDefaultModeAndFollowArrowOtherwiseAsync()
    {
        var texts = new[]
        {
            "2024-01-02T03:04:05Z",
            "2024-01-02T03:04:05+05:30",
            "2024-01-02T03:04:05.123456789Z",
            "2024-01-02T03:04:05.123456789",
            "1.5",
            "01:02:03",
            "2024-01-02t03:04:05",
            "2024-01-02T03:04:05z",
            "2024/01/02",
        };
        await OnRowAsync(
            "'2024-01-02T03:04:05Z', '2024-01-02T03:04:05+05:30', '2024-01-02T03:04:05.123456789Z', '2024-01-02T03:04:05.123456789', '1.5', '01:02:03', '2024-01-02t03:04:05', '2024-01-02T03:04:05z', '2024/01/02'",
            reader =>
            {
                if (BehaviorDifference.NewDriverOnly("BD#text-get-date-time") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
                {
                    AssertIso(reader, 0, 2024, 1, 2, 3, 4, 5, 0, true);
                    AssertIso(reader, 1, 2024, 1, 1, 21, 34, 5, 0, true);
                    AssertIso(reader, 2, 2024, 1, 2, 3, 4, 5, 1_234_567, true);
                    AssertIso(reader, 3, 2024, 1, 2, 3, 4, 5, 1_234_567, false);
                    for (var i = 4; i < texts.Length; i++)
                        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetDateTime(i)).ErrorCode);

                    return;
                }

                for (var i = 0; i < texts.Length; i++)
                {
                    if (ResultFormatLane.IsJson)
                        GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(i), InvalidDataConversion);
                    else
                        AssertInstant(DateTime.Parse(texts[i], CultureInfo.CurrentCulture), reader.GetDateTime(i));
                }
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("'abc'")]
    [InlineData("''")]
    [InlineData("'2023-02-29'")]
    [InlineData("'123'")]
    public async Task UnparsedDateTextFailsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task HourTwentyFourFailsInDefaultModeAndFollowsTheRuntimeOnOldArrowAsync()
    {
        const string text = "2024-01-02T24:00:00";
        await OnRowAsync("'" + text + "'", reader =>
        {
            var oldArrow = !ResultFormatLane.IsJson
                && (OldConversionsFlag.IsEnabled || !BehaviorDifference.NewDriverOnly("BD#text-get-date-time"));
            if (oldArrow && DateTime.TryParse(text, CultureInfo.CurrentCulture, DateTimeStyles.None, out var parsed))
            {
                AssertInstant(parsed, reader.GetDateTime(0));
                return;
            }

            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task TimeOfDayParsesInDefaultModeAsync()
    {
        await OnRowAsync("'01:02:03', ' 01:02:03 ', '01:02:03.1', '01:02:03.123456789', '00:00:00', '23:59:59'", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#text-get-time-span-parses-time"))
            {
                Assert.Equal(new TimeSpan(1, 2, 3), ReadTimeSpan(reader, 0));
                Assert.Equal(new TimeSpan(1, 2, 3), ReadTimeSpan(reader, 1));
                Assert.Equal(new TimeSpan(1, 2, 3).Add(TimeSpan.FromTicks(1_000_000)), ReadTimeSpan(reader, 2));
                Assert.Equal(new TimeSpan(1, 2, 3).Add(TimeSpan.FromTicks(1_234_567)), ReadTimeSpan(reader, 3));
                Assert.Equal(TimeSpan.Zero, ReadTimeSpan(reader, 4));
                Assert.Equal(new TimeSpan(23, 59, 59), ReadTimeSpan(reader, 5));
                return;
            }

            for (var i = 0; i < 6; i++)
                GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader, i), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("'abc'")]
    [InlineData("''")]
    [InlineData("'1:02:03'")]
    [InlineData("'24:00:00'")]
    [InlineData("'01:02:03Z'")]
    public async Task TextThatIsNotATimeOfDayFailsGetTimeSpanAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader, 0), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task StructuredGettersFailAsync()
    {
        await OnRowAsync("'abc', NULL::VARCHAR", reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadArray(reader, 0), StructuredTypeRead);
            GetterMatrix.AssertSnowflakeError(() => ReadMap(reader, 0), StructuredTypeRead);
            GetterMatrix.AssertSnowflakeError(() => ReadObject(reader, 0), StructuredTypeRead);
            GetterMatrix.AssertSnowflakeError(() => ReadArray(reader, 1), StructuredTypeRead);
            GetterMatrix.AssertSnowflakeError(() => ReadMap(reader, 1), StructuredTypeRead);
            GetterMatrix.AssertSnowflakeError(() => ReadObject(reader, 1), StructuredTypeRead);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullRowTypedGettersFailAsync()
    {
        await OnRowAsync("NULL::VARCHAR", reader =>
        {
            var newDriver = BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw");
            if (newDriver)
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(0)).ErrorCode);

            if (newDriver && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChars(0, 0, null, 0, 0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBytes(0, 0, null, 0, 0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetStream(0)).ErrorCode);
            }
            else if (ResultFormatLane.IsJson)
            {
                Assert.Throws<NullReferenceException>(() => reader.GetChar(0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
            }
            else
            {
                if (!newDriver)
                    Assert.Throws<InvalidCastException>(() => reader.GetChar(0));

                Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
                Assert.Equal(0L, reader.GetChars(0, 0, new char[1], 0, 1));
                Assert.Throws<ArgumentException>(() => reader.GetChars(0, 1, new char[1], 0, 1));
                Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
                Assert.Equal(0L, reader.GetBytes(0, 0, new byte[1], 0, 1));
                Assert.Throws<ArgumentException>(() => reader.GetBytes(0, 1, new byte[1], 0, 1));
                using var stream = reader.GetStream(0);
                Assert.Equal(-1, stream.ReadByte());
            }

            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader, 0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private Task OnRowAsync(string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowAsync(_fixture, _output, selectList, assert, cancellationToken);

    private static void AssertInstant(DateTime expected, DateTime actual)
    {
        Assert.Equal(expected, actual);
        Assert.Equal(expected.Kind, actual.Kind);
    }

    private static void AssertIntegral(DbDataReader reader, int ordinal, int expected)
    {
        Assert.Equal((short)expected, reader.GetInt16(ordinal));
        Assert.Equal(expected, reader.GetInt32(ordinal));
        Assert.Equal((long)expected, reader.GetInt64(ordinal));
    }

    private static void AssertIntegralAndDecimal(DbDataReader reader, int ordinal, int expected)
    {
        AssertIntegral(reader, ordinal, expected);
        Assert.Equal((decimal)expected, reader.GetDecimal(ordinal));
    }

    private static void AssertIso(DbDataReader reader, int ordinal, int year, int month, int day, int hour, int minute, int second, int ticks, bool utc)
    {
        var expected = new DateTime(year, month, day, hour, minute, second, utc ? DateTimeKind.Utc : DateTimeKind.Unspecified).AddTicks(ticks);
        AssertInstant(expected, reader.GetDateTime(ordinal));
    }

    private static TimeSpan ReadTimeSpan(DbDataReader reader, int ordinal)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            return oldReader.GetTimeSpan(ordinal);

        return Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(ordinal);
    }

    private static void ReadArray(DbDataReader reader, int ordinal)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetArray<int>(ordinal);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetArray<int>(ordinal);
    }

    private static void ReadMap(DbDataReader reader, int ordinal)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetMap<string, int>(ordinal);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetMap<string, int>(ordinal);
    }

    private static void ReadObject(DbDataReader reader, int ordinal)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetObject<object>(ordinal);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetObject<object>(ordinal);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TextGetterMatrixTest : TextGetterMatrixTestBase
{
    public TextGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TextGetterMatrixOldConversionsTest : TextGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public TextGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
