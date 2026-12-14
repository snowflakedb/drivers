extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class BinaryGetterMatrixTestBase : IClassFixture<ITFixture>
{
    public static readonly TheoryData<string, string> HexValues = new()
    {
        { "TO_BINARY('', 'HEX')", "" },
        { "X'48656C6C6F'", "48656C6C6F" },
        { "X'00FF80'", "00FF80" },
        { "X'10'", "10" },
        { "X'01'", "01" },
        { "X'0A'", "0A" },
        { "X'FFFF'", "FFFF" },
        { "X'414243'", "414243" },
        { "X'C3A9'", "C3A9" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF" },
    };

    public static readonly TheoryData<string, string, string> ByteCases = new()
    {
        { "TO_BINARY('', 'HEX')", "", "value" },
        { "X'10'", "10", "value" },
        { "X'01'", "01", "value" },
        { "X'48656C6C6F'", "48656C6C6F", "format" },
        { "X'00FF80'", "00FF80", "format" },
        { "X'0A'", "0A", "format" },
        { "X'FFFF'", "FFFF", "format" },
        { "X'C3A9'", "C3A9", "format" },
        { "X'414243'", "414243", "overflow" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF", "overflow" },
    };

    public static readonly TheoryData<string, string, string> Int16Cases = new()
    {
        { "TO_BINARY('', 'HEX')", "", "value" },
        { "X'10'", "10", "value" },
        { "X'01'", "01", "value" },
        { "X'48656C6C6F'", "48656C6C6F", "format" },
        { "X'00FF80'", "00FF80", "format" },
        { "X'0A'", "0A", "format" },
        { "X'FFFF'", "FFFF", "format" },
        { "X'C3A9'", "C3A9", "format" },
        { "X'414243'", "414243", "overflow" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF", "overflow" },
    };

    public static readonly TheoryData<string, string, string> Int32Cases = new()
    {
        { "TO_BINARY('', 'HEX')", "", "value" },
        { "X'10'", "10", "value" },
        { "X'01'", "01", "value" },
        { "X'414243'", "414243", "value" },
        { "X'48656C6C6F'", "48656C6C6F", "format" },
        { "X'00FF80'", "00FF80", "format" },
        { "X'0A'", "0A", "format" },
        { "X'FFFF'", "FFFF", "format" },
        { "X'C3A9'", "C3A9", "format" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF", "overflow" },
    };

    public static readonly TheoryData<string, string, string> Int64Cases = new()
    {
        { "TO_BINARY('', 'HEX')", "", "value" },
        { "X'10'", "10", "value" },
        { "X'01'", "01", "value" },
        { "X'414243'", "414243", "value" },
        { "X'48656C6C6F'", "48656C6C6F", "format" },
        { "X'00FF80'", "00FF80", "format" },
        { "X'0A'", "0A", "format" },
        { "X'FFFF'", "FFFF", "format" },
        { "X'C3A9'", "C3A9", "format" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF", "format" },
    };

    public static readonly TheoryData<string, string, string> DecimalCases = new()
    {
        { "TO_BINARY('', 'HEX')", "", "value" },
        { "X'10'", "10", "value" },
        { "X'01'", "01", "value" },
        { "X'414243'", "414243", "value" },
        { "X'48656C6C6F'", "48656C6C6F", "format" },
        { "X'00FF80'", "00FF80", "format" },
        { "X'0A'", "0A", "format" },
        { "X'FFFF'", "FFFF", "format" },
        { "X'C3A9'", "C3A9", "format" },
        { "X'00112233445566778899AABBCCDDEEFF'", "00112233445566778899AABBCCDDEEFF", "format" },
    };

    public static readonly TheoryData<string, string> FloatCases = new()
    {
        { "X'10'", "10" },
        { "X'01'", "01" },
        { "X'414243'", "414243" },
    };

    public static readonly TheoryData<string> FloatRejections = new()
    {
        "TO_BINARY('', 'HEX')",
        "X'48656C6C6F'",
        "X'00FF80'",
        "X'0A'",
        "X'FFFF'",
        "X'C3A9'",
        "X'00112233445566778899AABBCCDDEEFF'",
    };

    public static readonly TheoryData<string> GuidRejections = new()
    {
        "TO_BINARY('', 'HEX')",
        "X'48656C6C6F'",
        "X'10'",
        "X'0A'",
        "X'414243'",
    };

    public static readonly TheoryData<string> StructuredRejections = new()
    {
        "TO_BINARY('', 'HEX')",
        "X'48656C6C6F'",
        "X'10'",
    };

    private const int HugeBytes = 64 * 1024 * 1024;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected BinaryGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task ValueIsTheRawBytesAsync(string expression, string hex)
    {
        var expected = FromHex(hex);
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
            Assert.Equal("BINARY", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));
            var value = reader.GetValue(0);
            Assert.Equal(expected, Assert.IsType<byte[]>(value));
            Assert.Equal(value, reader.GetFieldValue<object>(0));
            Assert.Equal(expected, reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task StringIsUpperHexAsync(string expression, string hex)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            AssertText(reader, hex);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task CharsFollowTheConversionModeAsync(string expression, string hex)
    {
        var bytes = FromHex(hex);
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader => AssertChars(reader, hex, Encoding.UTF8.GetString(bytes), ByteChars(bytes)), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task BytesAreTheRawBytesAsync(string expression, string hex)
    {
        var expected = FromHex(hex);
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader => GetterMatrix.AssertBytes(reader, 0, expected), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task SixHundredBytesKeepTheirPatternAsync()
    {
        var expected = Enumerable.Repeat((byte)0xAB, 600).ToArray();
        await GetterMatrix.OnRowAsync(_fixture, _output, "TO_BINARY(REPEAT('AB', 600), 'HEX')", reader =>
        {
            Assert.Equal(expected, Assert.IsType<byte[]>(reader.GetValue(0)));
            GetterMatrix.AssertBytes(reader, 0, expected);
            var hexChars = new char[expected.Length * 2];
            for (var i = 0; i < expected.Length; i++)
            {
                hexChars[2 * i] = 'A';
                hexChars[(2 * i) + 1] = 'B';
            }

            var hex = new string(hexChars);
            AssertChars(reader, hex, new string('\uFFFD', expected.Length), new string('\u00AB', expected.Length));
            AssertText(reader, hex);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task SixtyFourMegabytesReportTheirLengthAndAWindowAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, $"TO_BINARY(REPEAT('41', {HugeBytes}), 'HEX')", reader =>
        {
            Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
            Assert.Equal("BINARY", reader.GetDataTypeName(0));
            Assert.Equal(HugeBytes, reader.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(HugeBytes, reader.GetBytes(0, HugeBytes + 5L, null, 0, 0));
            if (BehaviorDifference.NewDriverOnly("BD#binary-get-chars-hex") && !OldConversionsFlag.IsEnabled)
                Assert.Equal(2L * HugeBytes, reader.GetChars(0, 0, null, 0, 0));

            var head = new byte[4];
            Assert.Equal(4, reader.GetBytes(0, 0, head, 0, head.Length));
            Assert.Equal(new byte[] { 0x41, 0x41, 0x41, 0x41 }, head);

            var tail = new byte[2];
            Assert.Equal(2, reader.GetBytes(0, HugeBytes - 2L, tail, 0, tail.Length));
            Assert.Equal(new byte[] { 0x41, 0x41 }, tail);
            Assert.Equal(0, reader.GetBytes(0, HugeBytes, tail, 0, 1));
            Assert.Throws<ArgumentException>(() => reader.GetBytes(0, HugeBytes + 1L, tail, 0, 1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task BooleanFollowsTheFirstHexCharacterAsync(string expression, string hex)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            if (hex.Length == 0)
            {
                AssertHexNumber(() => reader.GetBoolean(0), () => Assert.Throws<IndexOutOfRangeException>(() => reader.GetBoolean(0)), oldJsonThrows: true);
                return;
            }

            AssertHexNumber(() => reader.GetBoolean(0), () => Assert.Equal(hex[0] == '1', reader.GetBoolean(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(HexValues))]
    public async Task CharIsTheFirstHexCharacterAsync(string expression, string hex)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            if (hex.Length == 0)
            {
                AssertHexNumber(() => reader.GetChar(0), () => Assert.Throws<IndexOutOfRangeException>(() => reader.GetChar(0)), oldJsonThrows: true);
                return;
            }

            AssertHexNumber(() => reader.GetChar(0), () => Assert.Equal(hex[0], reader.GetChar(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ByteCases))]
    public async Task ByteParsesTheHexTextAsync(string expression, string hex, string kind) =>
        await IntegerAsync(expression, hex, kind, static reader => reader.GetByte(0), byte.Parse, TestContext.Current.CancellationToken).ConfigureAwait(false);

    [SnowflakeTheory]
    [MemberData(nameof(Int16Cases))]
    public async Task Int16ParsesTheHexTextAsync(string expression, string hex, string kind) =>
        await IntegerAsync(expression, hex, kind, static reader => reader.GetInt16(0), short.Parse, TestContext.Current.CancellationToken).ConfigureAwait(false);

    [SnowflakeTheory]
    [MemberData(nameof(Int32Cases))]
    public async Task Int32ParsesTheHexTextAsync(string expression, string hex, string kind) =>
        await IntegerAsync(expression, hex, kind, static reader => reader.GetInt32(0), int.Parse, TestContext.Current.CancellationToken).ConfigureAwait(false);

    [SnowflakeTheory]
    [MemberData(nameof(Int64Cases))]
    public async Task Int64ParsesTheHexTextAsync(string expression, string hex, string kind) =>
        await IntegerAsync(expression, hex, kind, static reader => reader.GetInt64(0), long.Parse, TestContext.Current.CancellationToken).ConfigureAwait(false);

    [SnowflakeTheory]
    [MemberData(nameof(DecimalCases))]
    public async Task DecimalParsesTheHexTextAsync(string expression, string hex, string kind)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            switch (kind)
            {
                case "value":
                    var text = hex.Length == 0 ? "0" : hex;
                    AssertHexNumber(
                        () => reader.GetDecimal(0),
                        () => Assert.Equal(decimal.Parse(text, CultureInfo.InvariantCulture), reader.GetDecimal(0)));
                    break;
                case "format":
                    AssertHexNumber(
                        () => reader.GetDecimal(0),
                        () => Assert.Throws<FormatException>(() => reader.GetDecimal(0)),
                        oldJsonThrows: true);
                    break;
                default:
                    Assert.Fail(kind);
                    break;
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(FloatCases))]
    public async Task DoubleParsesTheHexTextAsync(string expression, string hex)
    {
        var expected = double.Parse(hex, CultureInfo.InvariantCulture);
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader => AssertHexNumber(() => reader.GetDouble(0), () => Assert.Equal(expected, reader.GetDouble(0))), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(FloatRejections))]
    public async Task DoubleRejectsHexThatIsNotANumberAsync(string expression)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
            AssertHexNumber(() => reader.GetDouble(0), () => Assert.Throws<FormatException>(() => reader.GetDouble(0)), oldJsonThrows: true), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(FloatCases))]
    public async Task FloatIsTheHexTextParsedAsADoubleAsync(string expression, string hex)
    {
        var expected = (float)double.Parse(hex, CultureInfo.InvariantCulture);
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader => AssertHexNumber(() => reader.GetFloat(0), () => Assert.Equal(expected, reader.GetFloat(0))), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(FloatRejections))]
    public async Task FloatRejectsHexThatIsNotANumberAsync(string expression)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
            AssertHexNumber(() => reader.GetFloat(0), () => Assert.Throws<FormatException>(() => reader.GetFloat(0)), oldJsonThrows: true), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GuidParsesThirtyTwoHexDigitsAsync()
    {
        var expected = Guid.Parse("00112233445566778899aabbccddeeff");
        await GetterMatrix.OnRowAsync(_fixture, _output,
            "X'00112233445566778899AABBCCDDEEFF'",
            reader =>
            {
                if (BehaviorDifference.NewDriverOnly("BD#binary-get-guid-from-16-bytes"))
                {
                    Assert.Equal(expected, reader.GetGuid(0));
                    return;
                }

                if (!ResultFormatLane.IsJson)
                {
                    Assert.Throws<FormatException>(() => reader.GetGuid(0));
                    return;
                }

                Assert.Equal(expected, reader.GetGuid(0));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(GuidRejections))]
    public async Task GuidRejectsTextThatIsNotAGuidAsync(string expression)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException)), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(StructuredRejections))]
    public async Task DateTimeIsRejectedAsync(string expression)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(InvalidCastException)), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(StructuredRejections))]
    public async Task TimeSpanIsRejectedAsync(string expression)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), 270003), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task StructuredGettersRejectABinaryColumnAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "X'48656C6C6F'", reader =>
        {
            GetterMatrix.AssertSnowflakeError(
                () =>
                {
                    if (reader is OldSnowflakeDbDataReader old)
                        old.GetArray<int>(0);
                    else
                        Assert.IsType<SnowflakeDbDataReader>(reader).GetArray<int>(0);
                },
                270062);
            GetterMatrix.AssertSnowflakeError(
                () =>
                {
                    if (reader is OldSnowflakeDbDataReader old)
                        old.GetMap<string, int>(0);
                    else
                        Assert.IsType<SnowflakeDbDataReader>(reader).GetMap<string, int>(0);
                },
                270062);
            GetterMatrix.AssertSnowflakeError(
                () =>
                {
                    if (reader is OldSnowflakeDbDataReader old)
                        old.GetObject<object>(0);
                    else
                        Assert.IsType<SnowflakeDbDataReader>(reader).GetObject<object>(0);
                },
                270062);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullRowFailsTypedReadsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "CAST(NULL AS BINARY)", reader =>
        {
            Assert.True(reader.IsDBNull(0));
            Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
            Assert.Equal("BINARY", reader.GetDataTypeName(0));
            Assert.Equal(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());

            var bytes = new byte[1];
            var chars = new char[1];
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetBytes(0, -1, bytes, 0, 1));
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetBytes(0, -1, null, 0, 0));
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetChars(0, -1, chars, 0, 1));
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetChars(0, -1, null, 0, 0));
            GetterMatrix.AssertFails(() => reader.GetBytes(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetChars(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetStream(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private async Task IntegerAsync<T>(
        string expression,
        string hex,
        string kind,
        Func<DbDataReader, T> read,
        Func<string, T> parse,
        CancellationToken cancellationToken)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, expression, reader =>
        {
            switch (kind)
            {
                case "value":
                    var text = hex.Length == 0 ? "0" : hex;
                    AssertHexNumber(() => read(reader), () => Assert.Equal(parse(text), read(reader)));
                    break;
                case "format":
                    AssertHexNumber(() => read(reader), () => Assert.Throws<FormatException>(() => read(reader)), oldJsonThrows: true);
                    break;
                case "overflow":
                    AssertHexNumber(() => read(reader), () => Assert.Throws<OverflowException>(() => read(reader)), oldJsonThrows: true);
                    break;
                default:
                    Assert.Fail(kind);
                    break;
            }
        }, cancellationToken).ConfigureAwait(false);
    }

    private static void AssertText(DbDataReader reader, string hex)
    {
        if (BehaviorDifference.NewDriverOnly("BD#binary-get-string-hex") && !OldConversionsFlag.IsEnabled)
        {
            Assert.Equal(hex, reader.GetString(0));
            using var text = reader.GetTextReader(0);
            Assert.Equal(hex, text.ReadToEnd());
            return;
        }

        var expected = ResultFormatLane.IsJson ? hex : "System.Byte[]";
        Assert.Equal(expected, reader.GetString(0));
        using var old = reader.GetTextReader(0);
        Assert.Equal(expected, old.ReadToEnd());
    }

    private static void AssertChars(DbDataReader reader, string hex, string utf8, string arrow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#binary-get-chars-hex") && !OldConversionsFlag.IsEnabled)
        {
            GetterMatrix.AssertChars(reader, 0, hex);
            return;
        }

        GetterMatrix.AssertChars(reader, 0, ResultFormatLane.IsJson ? utf8 : arrow);
    }

    private static void AssertHexNumber<T>(Func<T> read, Action oldJson, bool oldJsonThrows = false)
    {
        if (BehaviorDifference.NewDriverOnly("BD#binary-hex-text-not-a-number")
            && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson && !oldJsonThrows))
        {
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => read()).ErrorCode);
            return;
        }

        if (!ResultFormatLane.IsJson)
        {
            Assert.Throws<InvalidCastException>(() => read());
            return;
        }

        oldJson();
    }

    private static void ReadTimeSpan(DbDataReader reader)
    {
        if (reader is SnowflakeDbDataReader current)
        {
            current.GetTimeSpan(0);
            return;
        }

        Assert.IsType<OldSnowflakeDbDataReader>(reader).GetTimeSpan(0);
    }

    private static byte[] FromHex(string hex)
    {
        var bytes = new byte[hex.Length / 2];
        for (var i = 0; i < bytes.Length; i++)
            bytes[i] = byte.Parse(hex.Substring(i * 2, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture);

        return bytes;
    }

    private static string ByteChars(byte[] bytes)
    {
        var chars = new char[bytes.Length];
        for (var i = 0; i < bytes.Length; i++)
            chars[i] = (char)bytes[i];

        return new string(chars);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BinaryGetterMatrixTest : BinaryGetterMatrixTestBase
{
    public BinaryGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BinaryGetterMatrixOldConversionsTest : BinaryGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public BinaryGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
