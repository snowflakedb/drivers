using System.Globalization;
using System.Numerics;
using System.Text;
using Apache.Arrow;
using Apache.Arrow.Memory;
using Apache.Arrow.Types;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class DecfloatColumnConverterTest
{
    private const string Plain38 = "12300000000000000000000000000000000000";
    private const string Scale38 = "0.00000000000000000000000000000000000001";
    private const string Digits38 = "12345678901234567890123456789012345678";
    private const string PlainWithScale = "1234567890123456789012345678.9012345678";
    private const string Scientific100 = "1.2345678901234567890123456789012345678E100";

    private readonly DecfloatColumnConverter _converter = new(ConversionOptions.Default);

    private readonly DecfloatColumnConverter _json = new(new ConversionOptions(true, ResultShape.Json));

    private readonly DecfloatColumnConverter _arrow = new(new ConversionOptions(true, ResultShape.Arrow));

    private static Row Null => new(System.Array.Empty<byte>(), 0, false);

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsString()
    {
        Assert.Equal(typeof(string), _converter.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueAndStringAreTheFormattedNumber()
    {
        _converter.Bind(Batch(
            Value(0, 0),
            Value(15, -1),
            Value(-15, -1),
            Value(123456, -3),
            Value(150, -1),
            Value(1, 2)));

        Assert.Equal("0", Text(0));
        Assert.Equal("1.5", Text(1));
        Assert.Equal("-1.5", Text(2));
        Assert.Equal("123.456", Text(3));
        Assert.Equal("15.0", Text(4));
        Assert.Equal("100", Text(5));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringKeepsThePlainFormAt38DigitsAndUsesScientificPastIt()
    {
        _converter.Bind(Batch(
            Value(123, 35),
            Value(123, 36),
            Value(1, -38),
            Value(1, -39),
            Value(BigInteger.Parse(Digits38), -10),
            Value(BigInteger.Parse(Digits38), 63)));

        Assert.Equal(Plain38, Text(0));
        Assert.Equal("1.23E38", Text(1));
        Assert.Equal(Scale38, Text(2));
        Assert.Equal("1E-39", Text(3));
        Assert.Equal(PlainWithScale, Text(4));
        Assert.Equal(Scientific100, Text(5));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringUsesScientificNotationForExtremeExponents()
    {
        var max = BigInteger.Pow(2, 127) - 1;
        var min = -BigInteger.Pow(2, 127);
        _converter.Bind(Batch(
            Value(1, 16384),
            Value(1, -16383),
            Value(-1234, 7997),
            Value(9876, -8003),
            Value(max, 0),
            Value(min, 0)));

        Assert.Equal("1E16384", Text(0));
        Assert.Equal("1E-16383", Text(1));
        Assert.Equal("-1.234E8000", Text(2));
        Assert.Equal("9.876E-8000", Text(3));
        Assert.Equal("1.70141183460469231731687303715884105727E38", Text(4));
        Assert.Equal("-1.70141183460469231731687303715884105728E38", Text(5));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringReadsSignificandsOfEveryAcceptedWidth()
    {
        _converter.Bind(Batch(
            Value(Be(1), 0),
            Value(Be(-1), 0),
            Value(Be(255), 0),
            Value(Be(256), 0),
            Value(System.Array.Empty<byte>(), 9),
            Value(Be(BigInteger.Pow(2, 127) - 1), 0),
            Value(new byte[] { 0x00, 0x80 }, 0),
            Value(new byte[] { 0xFF, 0x7F }, 0),
            Value(new byte[] { 0xFF, 0x00 }, 0)));

        Assert.Single(Be(1));
        Assert.Equal(2, Be(255).Length);
        Assert.Equal(16, Be(BigInteger.Pow(2, 127) - 1).Length);
        Assert.Equal("1", Text(0));
        Assert.Equal("-1", Text(1));
        Assert.Equal("255", Text(2));
        Assert.Equal("256", Text(3));
        Assert.Equal("0", Text(4));
        Assert.Equal("1.70141183460469231731687303715884105727E38", Text(5));
        Assert.Equal("128", Text(6));
        Assert.Equal("-129", Text(7));
        Assert.Equal("-256", Text(8));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringUsesTheInvariantCultureWhateverTheCurrentCulture()
    {
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = TestCultures.UnicodeMinus();
        try
        {
            _converter.Bind(Batch(Value(-15, -1), Value(1, -16383)));

            Assert.Equal("-1.5", Text(0));
            Assert.Equal("1E-16383", Text(1));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StringReadsFieldsByNameWhenTheStructOrderIsReversed()
    {
        _converter.Bind(Batch(Value(15, -1), significandFirst: true));

        Assert.Equal("1.5", Text(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsDbNullAndGetStringReturnsNull()
    {
        _converter.Bind(Batch(Null));

        Assert.True(_converter.IsNull(0));
        Assert.Same(DBNull.Value, _converter.GetValue(0));
        Assert.Null(_converter.Get<string>(0));
        Assert.Same(DBNull.Value, _converter.Get<object>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TypedGettersOtherThanStringReportNullAsAConversionError()
    {
        _converter.Bind(Batch(Null));

        ConversionAssert.FailsForNull(() => _converter.Get<char>(0), "DECFLOAT", typeof(char));
        ConversionAssert.FailsForNull(() => _converter.Get<bool>(0), "DECFLOAT", typeof(bool));
        ConversionAssert.FailsForNull(() => _converter.Get<byte>(0), "DECFLOAT", typeof(byte));
        ConversionAssert.FailsForNull(() => _converter.Get<short>(0), "DECFLOAT", typeof(short));
        ConversionAssert.FailsForNull(() => _converter.Get<int>(0), "DECFLOAT", typeof(int));
        ConversionAssert.FailsForNull(() => _converter.Get<long>(0), "DECFLOAT", typeof(long));
        ConversionAssert.FailsForNull(() => _converter.Get<decimal>(0), "DECFLOAT", typeof(decimal));
        ConversionAssert.FailsForNull(() => _converter.Get<double>(0), "DECFLOAT", typeof(double));
        ConversionAssert.FailsForNull(() => _converter.Get<float>(0), "DECFLOAT", typeof(float));
        ConversionAssert.FailsForNull(() => _converter.Get<DateTime>(0), "DECFLOAT", typeof(DateTime));
        ConversionAssert.FailsForNull(() => _converter.Get<Guid>(0), "DECFLOAT", typeof(Guid));
        ConversionAssert.FailsForNull(() => _converter.Get<TimeSpan>(0), "DECFLOAT", typeof(TimeSpan));
        ConversionAssert.FailsForNull(() => _converter.GetBytes(0, 0, null, 0, 0), "DECFLOAT", typeof(byte[]));
        ConversionAssert.FailsForNull(() => _converter.GetChars(0, 0, null, 0, 0), "DECFLOAT", typeof(char[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharThrows()
    {
        _converter.Bind(Batch(Value(15, -1), Value(-15, -1), Value(0, 0)));

        ConversionAssert.Fails(() => _converter.Get<char>(0), "DECFLOAT", typeof(char));
        ConversionAssert.Fails(() => _converter.Get<char>(1), "DECFLOAT", typeof(char));
        ConversionAssert.Fails(() => _converter.Get<char>(2), "DECFLOAT", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanIsFalseOnlyForZero()
    {
        _converter.Bind(Batch(Value(15, -1), Value(-15, -1), Value(0, 0), Value(256, 0)));

        Assert.True(_converter.Get<bool>(0));
        Assert.True(_converter.Get<bool>(1));
        Assert.False(_converter.Get<bool>(2));
        Assert.True(_converter.Get<bool>(3));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ByteParsesAnIntegralValueInsideItsRange()
    {
        _converter.Bind(Batch(Value(0, 0), Value(255, 0), Value(256, 0), Value(15, -1)));

        Assert.Equal((byte)0, _converter.Get<byte>(0));
        Assert.Equal((byte)255, _converter.Get<byte>(1));
        ConversionAssert.Fails(() => _converter.Get<byte>(2), "DECFLOAT", typeof(byte));
        ConversionAssert.Fails(() => _converter.Get<byte>(3), "DECFLOAT", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersReadAnIntegralValueAndRejectAFractionOrAnOverflow()
    {
        _converter.Bind(Batch(
            Value(32767, 0),
            Value(32768, 0),
            Value(15, -1),
            Value(1, 100),
            Value(int.MaxValue, 0),
            Value((long)int.MaxValue + 1, 0)));

        Assert.Equal((short)32767, _converter.Get<short>(0));
        ConversionAssert.Fails(() => _converter.Get<short>(1), "DECFLOAT", typeof(short));
        ConversionAssert.Fails(() => _converter.Get<int>(2), "DECFLOAT", typeof(int));
        ConversionAssert.Fails(() => _converter.Get<long>(3), "DECFLOAT", typeof(long));
        Assert.Equal(int.MaxValue, _converter.Get<int>(4));
        Assert.Equal((long)int.MaxValue + 1, _converter.Get<long>(5));
        ConversionAssert.Fails(() => _converter.Get<int>(5), "DECFLOAT", typeof(int));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalRoundsToScale28AndRejectsAnOverflow()
    {
        _converter.Bind(Batch(
            Value(BigInteger.Parse("123456789012345678901234567891"), -5),
            Value(1, 100),
            Value(BigInteger.Parse(Digits38), 0),
            Value(15, -1)));

        Assert.Equal(1234567890123456789012345.6789m, _converter.Get<decimal>(0));
        ConversionAssert.Fails(() => _converter.Get<decimal>(1), "DECFLOAT", typeof(decimal));
        ConversionAssert.Fails(() => _converter.Get<decimal>(2), "DECFLOAT", typeof(decimal));
        Assert.Equal(1.5m, _converter.Get<decimal>(3));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalRoundsOnceToTheNearestValueWhenItDropsSeveralDigits()
    {
        _converter.Bind(Batch(
            Value(BigInteger.Parse("123456789012345678901234567749"), -30),
            Value(BigInteger.Parse("-123456789012345678901234567749"), -30),
            Value(BigInteger.Parse("12345678901234567890123456774999"), -32),
            Value(BigInteger.Parse("123456789012345678901234567650"), -30),
            Value(BigInteger.Parse("123456789012345678901234567750"), -30),
            Value(BigInteger.Parse("7922816251426433759354395033549"), -2),
            Value(BigInteger.Parse("7922816251426433759354395033550"), -2)));

        Assert.Equal(0.1234567890123456789012345677m, _converter.Get<decimal>(0));
        Assert.Equal(-0.1234567890123456789012345677m, _converter.Get<decimal>(1));
        Assert.Equal(0.1234567890123456789012345677m, _converter.Get<decimal>(2));
        Assert.Equal(0.1234567890123456789012345676m, _converter.Get<decimal>(3));
        Assert.Equal(0.1234567890123456789012345678m, _converter.Get<decimal>(4));
        Assert.Equal(decimal.MaxValue, _converter.Get<decimal>(5));
        ConversionAssert.Fails(() => _converter.Get<decimal>(6), "DECFLOAT", typeof(decimal));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalBelowResolutionIsZeroAndHalfEvenRoundsAtScale28()
    {
        _converter.Bind(Batch(
            Value(1, -100),
            Value(5, -29),
            Value(6, -29),
            Value(BigInteger.Parse("10000000000000000555111512312578270212"), -38)));

        Assert.Equal(0m, _converter.Get<decimal>(0));
        Assert.Equal(0m, _converter.Get<decimal>(1));
        Assert.Equal(0.0000000000000000000000000001m, _converter.Get<decimal>(2));
        Assert.Equal(0.1000000000000000055511151231m, _converter.Get<decimal>(3));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleParsesTheFormattedText()
    {
        _converter.Bind(Batch(Value(15, -1), Value(1, 100), Value(1, -100)));

        Assert.Equal(1.5d, _converter.Get<double>(0));
        Assert.Equal(1e100d, _converter.Get<double>(1));
        Assert.Equal(1e-100d, _converter.Get<double>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleIsAnInfinityOutsideItsRange()
    {
        var batch = Batch(Value(1, 16384), Value(-1234, 7997), Value(1, -16383));
        _converter.Bind(batch);
        _json.Bind(batch);
        _arrow.Bind(batch);

        foreach (var converter in new[] { _converter, _json, _arrow })
        {
            Assert.Equal(double.PositiveInfinity, converter.Get<double>(0));
            Assert.Equal(double.NegativeInfinity, converter.Get<double>(1));
            Assert.Equal(0d, converter.Get<double>(2));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FloatRejectsAFiniteValueOutsideItsRange()
    {
        _converter.Bind(Batch(Value(15, -1), Value(1, 100), Value(1, -100)));

        Assert.Equal(1.5f, _converter.Get<float>(0));
        ConversionAssert.Fails(() => _converter.Get<float>(1), "DECFLOAT", typeof(float));
        Assert.Equal(0f, _converter.Get<float>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsCopyTheFormattedText()
    {
        _converter.Bind(Batch(Value(15, -1)));
        var chars = new char[4];
        var bytes = new byte[4];

        Assert.Equal(3, _converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(2, _converter.GetChars(0, 1, chars, 0, 2));
        Assert.Equal(['.', '5', '\0', '\0'], chars);
        Assert.Equal(0, _converter.GetChars(0, 3, chars, 0, 2));
        Assert.Throws<ArgumentOutOfRangeException>(() => _converter.GetChars(0, -1, chars, 0, 2));
        Assert.Throws<ArgumentException>(() => _converter.GetChars(0, 4, chars, 0, 2));

        Assert.Equal(3, _converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(3, _converter.GetBytes(0, 0, bytes, 0, 4));
        Assert.Equal(Encoding.UTF8.GetBytes("1.5"), bytes.AsSpan(0, 3).ToArray());
        Assert.Throws<ArgumentException>(() => _converter.GetBytes(0, 4, bytes, 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DateTimeGuidAndTimeSpanRejectAFraction()
    {
        _converter.Bind(Batch(Value(15, -1)));

        ConversionAssert.Fails(() => _converter.Get<DateTime>(0), "DECFLOAT", typeof(DateTime));
        ConversionAssert.Fails(() => _converter.Get<Guid>(0), "DECFLOAT", typeof(Guid));
        ConversionAssert.Fails(() => _converter.Get<TimeSpan>(0), "DECFLOAT", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidParsesThirtyTwoIntegralDigitsInEveryMode()
    {
        const string digits32 = "12345678901234567890123456789012";
        var batch = Batch(Value(BigInteger.Parse(digits32, CultureInfo.InvariantCulture), 0));
        var expected = new Guid(digits32);

        foreach (var converter in new[] { _converter, _json, _arrow })
        {
            converter.Bind(batch);
            Assert.Equal(expected, converter.Get<Guid>(0));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnIntegralValueThatFormatsWithATrailingZeroIsThatInteger()
    {
        _converter.Bind(Batch(Value(150, -1)));

        Assert.Equal(15, _converter.Get<int>(0));
        Assert.Equal((byte)15, _converter.Get<byte>(0));
        Assert.Equal(15L, _converter.Get<long>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonUsesALowerCaseExponentAndOtherReadsFollowTheDefault()
    {
        var batch = Batch(Value(1, 100), Value(15, -1), Value(150, -1), Value(256, 0), Value(0, 0));
        _json.Bind(batch);

        Assert.Equal("1e100", _json.Get<string>(0));
        Assert.Equal('1', _json.Get<char>(0));
        Assert.True(_json.Get<bool>(0));
        Assert.True(_json.Get<bool>(2));
        Assert.False(_json.Get<bool>(3));
        Assert.False(_json.Get<bool>(4));
        ConversionAssert.Fails(() => _json.Get<int>(0), "DECFLOAT", typeof(int));
        ConversionAssert.Fails(() => _json.Get<int>(1), "DECFLOAT", typeof(int));
        Assert.Equal(15, _json.Get<int>(2));
        Assert.Equal(256, _json.Get<int>(3));
        ConversionAssert.Fails(() => _json.Get<byte>(3), "DECFLOAT", typeof(byte));
        ConversionAssert.Fails(() => _json.Get<decimal>(0), "DECFLOAT", typeof(decimal));
        Assert.Equal(1.5m, _json.Get<decimal>(1));
        AssertSameSingle(() => _json.Get<float>(0), "1E100", invariant: true);
        ConversionAssert.Fails(() => _json.Get<DateTime>(1), "DECFLOAT", typeof(DateTime));
        ConversionAssert.Fails(() => _json.Get<Guid>(1), "DECFLOAT", typeof(Guid));
        ConversionAssert.Fails(() => _json.Get<TimeSpan>(1), "DECFLOAT", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowParsesWithThePreviousDriversRulesAndOtherReadsFollowTheDefault()
    {
        var batch = Batch(Value(1, 100), Value(15, -1), Value(150, -1), Value(0, 0));
        _arrow.Bind(batch);

        Assert.Equal("1E100", _arrow.Get<string>(0));
        Assert.Equal('1', _arrow.Get<char>(0));
        Assert.True(_arrow.Get<bool>(0));
        ConversionAssert.Fails(() => _arrow.Get<byte>(1), "DECFLOAT", typeof(byte));
        ConversionAssert.Fails(() => _arrow.Get<int>(1), "DECFLOAT", typeof(int));
        Assert.Equal(15, _arrow.Get<int>(2));
        Assert.Equal(0, _arrow.Get<int>(3));
        ConversionAssert.Fails(() => _arrow.Get<decimal>(0), "DECFLOAT", typeof(decimal));
        Assert.Equal(1.5m, _arrow.Get<decimal>(1));
        AssertSameSingle(() => _arrow.Get<float>(0), "1E100", invariant: false);
        Assert.Equal(DateTime.Parse("1.5", CultureInfo.InvariantCulture), _arrow.Get<DateTime>(1));
        ConversionAssert.Fails(() => _arrow.Get<DateTime>(0), "DECFLOAT", typeof(DateTime));
        ConversionAssert.Fails(() => _arrow.Get<Guid>(1), "DECFLOAT", typeof(Guid));
        ConversionAssert.Fails(() => _arrow.Get<TimeSpan>(1), "DECFLOAT", typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNullCopiesNothingAndOtherNullReadsFail()
    {
        _arrow.Bind(Batch(Null));
        _json.Bind(Batch(Null));

        Assert.Equal(0, _arrow.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0, _arrow.GetChars(0, 0, null, 0, 0));
        ConversionAssert.FailsForNull(() => _arrow.Get<char>(0), "DECFLOAT", typeof(char));
        ConversionAssert.FailsForNull(() => _arrow.Get<Guid>(0), "DECFLOAT", typeof(Guid));
        ConversionAssert.FailsForNull(() => _arrow.Get<DateTime>(0), "DECFLOAT", typeof(DateTime));
        ConversionAssert.FailsForNull(() => _arrow.Get<TimeSpan>(0), "DECFLOAT", typeof(TimeSpan));
        ConversionAssert.FailsForNull(() => _json.Get<char>(0), "DECFLOAT", typeof(char));
        ConversionAssert.FailsForNull(() => _json.Get<Guid>(0), "DECFLOAT", typeof(Guid));
        ConversionAssert.FailsForNull(() => _json.Get<DateTime>(0), "DECFLOAT", typeof(DateTime));
        ConversionAssert.FailsForNull(() => _json.Get<TimeSpan>(0), "DECFLOAT", typeof(TimeSpan));
        foreach (var converter in new[] { _arrow, _json })
        {
            ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "DECFLOAT", typeof(bool));
            ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "DECFLOAT", typeof(byte));
            ConversionAssert.FailsForNull(() => converter.Get<short>(0), "DECFLOAT", typeof(short));
            ConversionAssert.FailsForNull(() => converter.Get<int>(0), "DECFLOAT", typeof(int));
            ConversionAssert.FailsForNull(() => converter.Get<long>(0), "DECFLOAT", typeof(long));
            ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "DECFLOAT", typeof(decimal));
            ConversionAssert.FailsForNull(() => converter.Get<double>(0), "DECFLOAT", typeof(double));
            ConversionAssert.FailsForNull(() => converter.Get<float>(0), "DECFLOAT", typeof(float));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersAcceptTheirRangeEdgesAndRejectOneBeyondInEveryMode()
    {
        var batch = Batch(
            Value(short.MinValue, 0),
            Value(short.MaxValue, 0),
            Value(short.MinValue - 1, 0),
            Value(short.MaxValue + 1, 0),
            Value(int.MinValue, 0),
            Value(int.MaxValue, 0),
            Value((long)int.MinValue - 1, 0),
            Value((long)int.MaxValue + 1, 0),
            Value(long.MinValue, 0),
            Value(long.MaxValue, 0),
            Value(-(BigInteger.One << 63) - 1, 0),
            Value(BigInteger.One << 63, 0),
            Value(-1, 0),
            Value(256, 0));

        foreach (var converter in new[] { _converter, _json, _arrow })
        {
            converter.Bind(batch);

            Assert.Equal(short.MinValue, converter.Get<short>(0));
            Assert.Equal(short.MaxValue, converter.Get<short>(1));
            ConversionAssert.Fails(() => converter.Get<short>(2), "DECFLOAT", typeof(short));
            ConversionAssert.Fails(() => converter.Get<short>(3), "DECFLOAT", typeof(short));
            Assert.Equal(int.MinValue, converter.Get<int>(4));
            Assert.Equal(int.MaxValue, converter.Get<int>(5));
            ConversionAssert.Fails(() => converter.Get<int>(6), "DECFLOAT", typeof(int));
            ConversionAssert.Fails(() => converter.Get<int>(7), "DECFLOAT", typeof(int));
            Assert.Equal(long.MinValue, converter.Get<long>(8));
            Assert.Equal(long.MaxValue, converter.Get<long>(9));
            ConversionAssert.Fails(() => converter.Get<long>(10), "DECFLOAT", typeof(long));
            ConversionAssert.Fails(() => converter.Get<long>(11), "DECFLOAT", typeof(long));
            ConversionAssert.Fails(() => converter.Get<byte>(12), "DECFLOAT", typeof(byte));
            ConversionAssert.Fails(() => converter.Get<byte>(13), "DECFLOAT", typeof(byte));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FloatAcceptsTheRangeEdgeAndRejectsAValueThatRoundsPastIt()
    {
        _converter.Bind(Batch(
            Value(BigInteger.Parse("34028234663852885981170418348451692544"), 1),
            Value(34028235, 31),
            Value(-34028235, 31),
            Value(34028236, 31),
            Value(-34028236, 31)));

        Assert.Equal(float.MaxValue, _converter.Get<float>(0));
        Assert.Equal(float.MaxValue, _converter.Get<float>(1));
        Assert.Equal(float.MinValue, _converter.Get<float>(2));
        ConversionAssert.Fails(() => _converter.Get<float>(3), "DECFLOAT", typeof(float));
        ConversionAssert.Fails(() => _converter.Get<float>(4), "DECFLOAT", typeof(float));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonParsesWithTheInvariantCultureAndOldArrowWithTheCurrentCulture()
    {
        var batch = Batch(Value(15, -1));
        _converter.Bind(batch);
        _json.Bind(batch);
        _arrow.Bind(batch);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CommaDecimalCulture();
        try
        {
            foreach (var converter in new[] { _converter, _json })
            {
                Assert.Equal(1.5d, converter.Get<double>(0));
                Assert.Equal(1.5f, converter.Get<float>(0));
                Assert.Equal(1.5m, converter.Get<decimal>(0));
            }

            Assert.Equal(15d, _arrow.Get<double>(0));
            Assert.Equal(15f, _arrow.Get<float>(0));
            Assert.Equal(15m, _arrow.Get<decimal>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnbindDropsTheBatch()
    {
        _converter.Bind(Batch(Value(1, 0)));
        _converter.Unbind();

        Assert.True(_converter.IsNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnArrowTypeSfCoreDoesNotSendForDecfloatIsAnInternalError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => _converter.Bind(UnitBatches.Strings("1.5")));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ASignificandLongerThan16BytesIsAnInternalError()
    {
        _converter.Bind(Batch(Value(new byte[17], 0)));

        var exception = Assert.Throws<SnowflakeDriverException>(() => _converter.Get<string>(0));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ANullExponentOnAPresentRowIsAnInternalError()
    {
        _converter.Bind(NullExponent());

        var exception = Assert.Throws<SnowflakeDriverException>(() => _converter.Get<string>(0));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static void AssertSameSingle(Func<float> read, string text, bool invariant)
    {
        try
        {
            var expected = invariant
                ? Convert.ToSingle(text, CultureInfo.InvariantCulture)
                : Convert.ToSingle(text);
            Assert.Equal(expected, read());
        }
        catch (OverflowException)
        {
            ConversionAssert.Fails(() => read(), "DECFLOAT", typeof(float));
        }
    }

    private static CultureInfo CommaDecimalCulture()
    {
        var culture = (CultureInfo)CultureInfo.InvariantCulture.Clone();
        culture.NumberFormat.NumberDecimalSeparator = ",";
        culture.NumberFormat.NumberGroupSeparator = ".";
        return culture;
    }

    private string Text(int row)
    {
        var value = Assert.IsType<string>(_converter.GetValue(row));
        Assert.Equal(value, _converter.Get<string>(row));
        return value;
    }

    private static byte[] Be(BigInteger value)
    {
        var little = value.ToByteArray();
        if (little.Length > 16)
            throw new InvalidOperationException($"A test significand needs {little.Length} bytes.");

        System.Array.Reverse(little);
        return little;
    }

    private static Row Value(BigInteger significand, short exponent) => new(Be(significand), exponent, true);

    private static Row Value(byte[] significand, short exponent) => new(significand, exponent, true);

    private static StructArray Batch(params Row[] rows) => Batch(rows, significandFirst: false);

    private static StructArray Batch(Row row, bool significandFirst) => Batch([row], significandFirst);

    private static StructArray Batch(Row[] rows, bool significandFirst)
    {
        var exponents = new Int16Array.Builder();
        var significands = new BinaryArray.Builder();
        var validity = new ArrowBuffer.BitmapBuilder(rows.Length);
        var nulls = 0;
        foreach (var row in rows)
        {
            validity.Append(row.Present);
            if (!row.Present)
            {
                exponents.AppendNull();
                significands.AppendNull();
                nulls++;
                continue;
            }

            exponents.Append(row.Exponent);
            significands.Append(row.Significand.AsSpan());
        }

        var allocator = MemoryAllocator.Default.Value;
        var exponent = new Field("exponent", new Int16Type(), nullable: true);
        var significand = new Field("significand", new BinaryType(), nullable: true);
        Field[] fields = significandFirst ? [significand, exponent] : [exponent, significand];
        IArrowArray[] arrays = significandFirst
            ? [significands.Build(allocator), exponents.Build(allocator)]
            : [exponents.Build(allocator), significands.Build(allocator)];
        return new StructArray(new StructType(fields), rows.Length, arrays, validity.Build(allocator), nulls);
    }

    private static StructArray NullExponent()
    {
        var allocator = MemoryAllocator.Default.Value;
        var exponents = new Int16Array.Builder().AppendNull().Build(allocator);
        var significands = new BinaryArray.Builder().Append(new byte[] { 1 }.AsSpan()).Build(allocator);
        var validity = new ArrowBuffer.BitmapBuilder(1).Append(true).Build(allocator);
        var type = new StructType([
            new Field("exponent", new Int16Type(), nullable: true),
            new Field("significand", new BinaryType(), nullable: true),
        ]);
        return new StructArray(type, 1, [exponents, significands], validity, nullCount: 0);
    }

    private readonly record struct Row(byte[] Significand, short Exponent, bool Present);
}
