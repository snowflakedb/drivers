using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class BinaryColumnConverterTest
{
    private static readonly byte[] Hello = "Hello"u8.ToArray();

    private static readonly byte[] GuidBytes =
    [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF,
    ];

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueAndBytesAreTheRawBytesInEveryMode()
    {
        foreach (var converter in AllModes())
        {
            converter.Bind(Bytes(Hello, new byte[] { 0x01, 0x02, 0x03, 0x04 }));

            Assert.Equal(typeof(byte[]), converter.FieldType);
            Assert.Equal(Hello, Assert.IsType<byte[]>(converter.GetValue(0)));
            Assert.Equal(Hello, converter.Get<byte[]>(0));

            var buffer = new byte[] { 0xFF, 0xFF, 0xFF, 0xFF };
            Assert.Equal(4, converter.GetBytes(1, long.MaxValue, null, 0, 0));
            Assert.Equal(2, converter.GetBytes(1, 1, buffer, 1, 2));
            Assert.Equal(new byte[] { 0xFF, 0x02, 0x03, 0xFF }, buffer);
            Assert.Equal(0, converter.GetBytes(1, 4, buffer, 0, 4));
            Assert.Throws<ArgumentOutOfRangeException>(() => converter.GetBytes(1, -1, buffer, 0, 1));
            Assert.Equal(4, converter.GetBytes(1, -1, null, 0, 0));
            Assert.Throws<ArgumentException>(() => converter.GetBytes(1, 5, buffer, 0, 1));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultModeIsHexForBothShapes()
    {
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            foreach (var shape in new[] { ResultShape.Json, ResultShape.Arrow })
            {
                var converter = New(old: false, shape);
                converter.Bind(Bytes(Hello, new byte[] { 0x00, 0xFF, 0x80 }, new byte[] { 0xC3, 0xA9 }, GuidBytes, System.Array.Empty<byte>()));

                Assert.Equal("48656C6C6F", converter.Get<string>(0));
                Assert.Equal("48656C6C6F", ReadChars(converter, 0));
                Assert.Equal("00FF80", ReadChars(converter, 1));
                Assert.Equal("C3A9", ReadChars(converter, 2));
                Assert.Equal("00112233445566778899AABBCCDDEEFF", converter.Get<string>(3));
                Assert.Equal(string.Empty, converter.Get<string>(4));
                Assert.Equal(string.Empty, ReadChars(converter, 4));
                Assert.Equal(Guid.Parse("00112233-4455-6677-8899-aabbccddeeff"), converter.Get<Guid>(3));

                ConversionAssert.Fails(() => converter.Get<bool>(0), "BINARY", typeof(bool));
                ConversionAssert.Fails(() => converter.Get<char>(0), "BINARY", typeof(char));
                ConversionAssert.Fails(() => converter.Get<byte>(0), "BINARY", typeof(byte));
                ConversionAssert.Fails(() => converter.Get<short>(0), "BINARY", typeof(short));
                ConversionAssert.Fails(() => converter.Get<int>(0), "BINARY", typeof(int));
                ConversionAssert.Fails(() => converter.Get<long>(0), "BINARY", typeof(long));
                ConversionAssert.Fails(() => converter.Get<decimal>(0), "BINARY", typeof(decimal));
                ConversionAssert.Fails(() => converter.Get<double>(0), "BINARY", typeof(double));
                ConversionAssert.Fails(() => converter.Get<float>(0), "BINARY", typeof(float));
                ConversionAssert.Fails(() => converter.Get<bool>(4), "BINARY", typeof(bool));
                ConversionAssert.Fails(() => converter.Get<char>(4), "BINARY", typeof(char));
                ConversionAssert.Fails(() => converter.Get<byte>(4), "BINARY", typeof(byte));
                ConversionAssert.Fails(() => converter.Get<Guid>(0), "BINARY", typeof(Guid));
                ConversionAssert.Fails(() => converter.Get<Guid>(4), "BINARY", typeof(Guid));
                ConversionAssert.Fails(() => converter.Get<DateTime>(0), "BINARY", typeof(DateTime));
                ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), "BINARY", typeof(TimeSpan));
            }
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultHexCharsCopyFromTheOffset()
    {
        var converter = New(old: false, ResultShape.Arrow);
        converter.Bind(Bytes(new byte[] { 0x00, 0xFF, 0x80 }, new byte[] { 0xC3, 0xA9 }));
        var buffer = new char[4];

        Assert.Equal(6, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(1, converter.GetChars(0, 1, buffer, 1, 1));
        Assert.Equal(new char[] { '\0', '0', '\0', '\0' }, buffer);
        Assert.Equal(2, converter.GetChars(0, 4, buffer, 0, 4));
        Assert.Equal(new char[] { '8', '0', '\0', '\0' }, buffer);
        Assert.Equal(0, converter.GetChars(0, 6, buffer, 0, 2));
        Assert.Throws<ArgumentOutOfRangeException>(() => converter.GetChars(0, -1, buffer, 0, 1));
        Assert.Equal(4, converter.GetChars(1, -1, null, 0, 0));
        Assert.Throws<ArgumentException>(() => converter.GetChars(1, 5, buffer, 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonParsesTheHexTextWhenThePreviousDriverCouldAndDecodesUtf8()
    {
        var converter = New(old: true, ResultShape.Json);
        converter.Bind(Bytes(
            System.Array.Empty<byte>(),
            new byte[] { 0x10 },
            new byte[] { 0x01 },
            new byte[] { 0x0A },
            new byte[] { 0x41, 0x42, 0x43 },
            new byte[] { 0xC3, 0xA9 },
            new byte[] { 0x00, 0xFF, 0x80 },
            GuidBytes));

        Assert.Equal(string.Empty, converter.Get<string>(0));
        Assert.Equal(string.Empty, ReadChars(converter, 0));
        Assert.Equal(0, converter.Get<byte>(0));
        Assert.Equal(0, converter.Get<short>(0));
        Assert.Equal(0, converter.Get<int>(0));
        Assert.Equal(0, converter.Get<long>(0));
        Assert.Equal(0m, converter.Get<decimal>(0));
        ConversionAssert.Fails(() => converter.Get<bool>(0), "BINARY", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(0), "BINARY", typeof(char));
        ConversionAssert.Fails(() => converter.Get<double>(0), "BINARY", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(0), "BINARY", typeof(float));
        ConversionAssert.Fails(() => converter.Get<Guid>(0), "BINARY", typeof(Guid));

        Assert.Equal("10", converter.Get<string>(1));
        Assert.True(converter.Get<bool>(1));
        Assert.Equal('1', converter.Get<char>(1));
        Assert.Equal(10, converter.Get<byte>(1));
        Assert.Equal(1, converter.Get<byte>(2));
        Assert.False(converter.Get<bool>(2));
        Assert.Equal('0', converter.Get<char>(2));
        ConversionAssert.Fails(() => converter.Get<byte>(3), "BINARY", typeof(byte));
        Assert.Equal(414243, converter.Get<int>(4));
        Assert.Equal(414243L, converter.Get<long>(4));
        Assert.Equal(414243m, converter.Get<decimal>(4));
        Assert.Equal(414243d, converter.Get<double>(4));
        Assert.Equal(414243f, converter.Get<float>(4));
        ConversionAssert.Fails(() => converter.Get<byte>(4), "BINARY", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<short>(4), "BINARY", typeof(short));

        Assert.Equal("\u00E9", ReadChars(converter, 5));
        Assert.Equal("\0\uFFFD\uFFFD", ReadChars(converter, 6));
        Assert.Equal(1, converter.GetChars(5, 0, null, 0, 0));

        ConversionAssert.Fails(() => converter.Get<int>(7), "BINARY", typeof(int));
        ConversionAssert.Fails(() => converter.Get<long>(7), "BINARY", typeof(long));
        ConversionAssert.Fails(() => converter.Get<decimal>(7), "BINARY", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(7), "BINARY", typeof(double));
        Assert.Equal(Guid.Parse("00112233-4455-6677-8899-aabbccddeeff"), converter.Get<Guid>(7));
        ConversionAssert.Fails(() => converter.Get<DateTime>(1), "BINARY", typeof(DateTime));
        ConversionAssert.Fails(() => converter.Get<TimeSpan>(1), "BINARY", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowUsesTheByteArrayTextAndWidensEachByteAndOtherReadsFollowTheDefault()
    {
        var converter = New(old: true, ResultShape.Arrow);
        converter.Bind(Bytes(System.Array.Empty<byte>(), Hello, new byte[] { 0x00, 0xFF, 0x80 }, new byte[] { 0xC3, 0xA9 }, GuidBytes));

        Assert.Equal("System.Byte[]", converter.Get<string>(0));
        Assert.Equal("System.Byte[]", converter.Get<string>(1));
        Assert.Equal(string.Empty, ReadChars(converter, 0));
        Assert.Equal("Hello", ReadChars(converter, 1));
        Assert.Equal("\0\u00FF\u0080", ReadChars(converter, 2));
        Assert.Equal("\u00C3\u00A9", ReadChars(converter, 3));
        ConversionAssert.Fails(() => converter.Get<bool>(1), "BINARY", typeof(bool));
        ConversionAssert.Fails(() => converter.Get<char>(1), "BINARY", typeof(char));
        ConversionAssert.Fails(() => converter.Get<byte>(1), "BINARY", typeof(byte));
        ConversionAssert.Fails(() => converter.Get<int>(1), "BINARY", typeof(int));
        ConversionAssert.Fails(() => converter.Get<decimal>(1), "BINARY", typeof(decimal));
        ConversionAssert.Fails(() => converter.Get<double>(1), "BINARY", typeof(double));
        ConversionAssert.Fails(() => converter.Get<float>(1), "BINARY", typeof(float));
        ConversionAssert.Fails(() => converter.Get<DateTime>(4), "BINARY", typeof(DateTime));
        ConversionAssert.Fails(() => converter.Get<Guid>(0), "BINARY", typeof(Guid));
        Assert.Equal(Guid.Parse("00112233-4455-6677-8899-aabbccddeeff"), converter.Get<Guid>(4));
        ConversionAssert.Fails(() => converter.Get<TimeSpan>(1), "BINARY", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullRowFailsTypedReadsInEveryMode()
    {
        foreach (var (old, shape) in new[] { (false, ResultShape.Json), (false, ResultShape.Arrow), (true, ResultShape.Json), (true, ResultShape.Arrow) })
        {
            var converter = New(old, shape);
            byte[]? missing = null;
            converter.Bind(Bytes(missing));

            Assert.True(converter.IsNull(0));
            Assert.Same(DBNull.Value, converter.GetValue(0));
            Assert.Null(converter.Get<string>(0));
            ConversionAssert.FailsForNull(() => converter.Get<byte[]>(0), "BINARY", typeof(byte[]));
            ConversionAssert.FailsForNull(() => converter.Get<char>(0), "BINARY", typeof(char));
            ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "BINARY", typeof(bool));
            ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "BINARY", typeof(byte));
            ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "BINARY", typeof(Guid));
            ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "BINARY", typeof(DateTime));
            ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "BINARY", typeof(TimeSpan));
            ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), "BINARY", typeof(byte[]));
            ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), "BINARY", typeof(char[]));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        var converter = New(old: false, ResultShape.Json);
        converter.Bind(Bytes(new byte[] { 0x01 }));
        converter.Unbind();

        Assert.True(converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnArrowTypeSfCoreDoesNotSendForBinaryIsAnInternalError()
    {
        var converter = New(old: false, ResultShape.Arrow);
        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(UnitBatches.Int64(1)));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static BinaryColumnConverter New(bool old, ResultShape shape) =>
        new(new ConversionOptions(old, shape));

    private static IEnumerable<BinaryColumnConverter> AllModes()
    {
        yield return New(old: false, ResultShape.Json);
        yield return New(old: false, ResultShape.Arrow);
        yield return New(old: true, ResultShape.Json);
        yield return New(old: true, ResultShape.Arrow);
    }

    private static string ReadChars(BinaryColumnConverter converter, int row)
    {
        var length = (int)converter.GetChars(row, 0, null, 0, 0);
        var buffer = new char[length];
        if (length > 0)
            Assert.Equal(length, converter.GetChars(row, 0, buffer, 0, length));

        return new string(buffer);
    }

    private static BinaryArray Bytes(params byte[]?[] values)
    {
        var builder = new BinaryArray.Builder();
        foreach (var value in values)
        {
            if (value is null)
                builder.AppendNull();
            else
                builder.Append(value.AsSpan());
        }

        return builder.Build();
    }
}
