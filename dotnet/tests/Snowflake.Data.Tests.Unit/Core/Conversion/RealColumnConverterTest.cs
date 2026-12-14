using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class RealColumnConverterCultureCollection
{
    public const string Name = "RealColumnConverterCulture";
}

[Collection(RealColumnConverterCultureCollection.Name)]
[Trait("Category", "Unit")]
public sealed class RealColumnConverterTest : IDisposable
{
    private const double NegativeZero = -0.0;
    private const double OneAndAHalf = 1.5;
    private const double TwoAndAHalf = 2.5;
    private const double PastMantissa = 9007199254740992d;
    private const double TwoToThe63 = 9223372036854775808d;

    private readonly CultureInfo _culture = CultureInfo.CurrentCulture;
    private readonly RealColumnConverter _standard = new(ConversionOptions.Default);
    private readonly RealColumnConverter _json = new(new ConversionOptions(true, ResultShape.Json));
    private readonly RealColumnConverter _arrow = new(new ConversionOptions(true, ResultShape.Arrow));

    public void Dispose() => CultureInfo.CurrentCulture = _culture;

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsDouble()
    {
        Assert.Equal(typeof(double), _standard.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueAndDoubleAreTheDoubleInEveryMode()
    {
        foreach (var converter in new[] { _standard, _json, _arrow })
        {
            converter.Bind(Doubles(NegativeZero, OneAndAHalf, double.NaN, double.PositiveInfinity, double.NegativeInfinity));

            Assert.Equal(NegativeZero, Assert.IsType<double>(converter.GetValue(0)));
            Assert.True(BitConverter.DoubleToInt64Bits((double)converter.GetValue(0)) < 0);
            Assert.True(BitConverter.DoubleToInt64Bits(converter.Get<double>(0)) < 0);
            Assert.Equal(OneAndAHalf, converter.Get<double>(1));
            Assert.True(double.IsNaN(converter.Get<double>(2)));
            Assert.Equal(double.PositiveInfinity, converter.Get<double>(3));
            Assert.Equal(double.NegativeInfinity, converter.Get<double>(4));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultFloatRejectsAFiniteValueOutsideTheFloatRange()
    {
        _standard.Bind(Doubles(OneAndAHalf, 1e-300, 1e300, -1e300, double.NaN, double.PositiveInfinity, double.NegativeInfinity));

        Assert.Equal(1.5f, _standard.Get<float>(0));
        Assert.Equal(0f, _standard.Get<float>(1));
        AssertFails(() => _standard.Get<float>(2), typeof(float));
        AssertFails(() => _standard.Get<float>(3), typeof(float));
        Assert.True(float.IsNaN(_standard.Get<float>(4)));
        Assert.Equal(float.PositiveInfinity, _standard.Get<float>(5));
        Assert.Equal(float.NegativeInfinity, _standard.Get<float>(6));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultFloatAcceptsADoubleThatRoundsToTheLargestFloat()
    {
        var halfwayToInfinity = (double)float.MaxValue + Math.Pow(2, 103);
        var belowHalfway = BitConverter.Int64BitsToDouble(BitConverter.DoubleToInt64Bits(halfwayToInfinity) - 1);
        _standard.Bind(Doubles(float.MaxValue, belowHalfway, halfwayToInfinity, -(double)float.MaxValue, -belowHalfway, -halfwayToInfinity));

        Assert.Equal(float.MaxValue, _standard.Get<float>(0));
        Assert.Equal(float.MaxValue, _standard.Get<float>(1));
        AssertFails(() => _standard.Get<float>(2), typeof(float));
        Assert.Equal(float.MinValue, _standard.Get<float>(3));
        Assert.Equal(float.MinValue, _standard.Get<float>(4));
        AssertFails(() => _standard.Get<float>(5), typeof(float));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowFloatCastsAFiniteValuePastTheFloatRangeToInfinity()
    {
        _arrow.Bind(Doubles(1e300, -1e300, double.PositiveInfinity));

        Assert.Equal(float.PositiveInfinity, _arrow.Get<float>(0));
        Assert.Equal(float.NegativeInfinity, _arrow.Get<float>(1));
        Assert.Equal(float.PositiveInfinity, _arrow.Get<float>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonFloatOfAFiniteValuePastTheFloatRangeFollowsTheRuntimeParse()
    {
        _json.Bind(Doubles(1e300, -1e300, double.PositiveInfinity, double.NegativeInfinity));

        if (RuntimeNumbers.ParseOverflowThrows)
        {
            AssertFails(() => _json.Get<float>(0), typeof(float));
            AssertFails(() => _json.Get<float>(1), typeof(float));
        }
        else
        {
            Assert.Equal(float.PositiveInfinity, _json.Get<float>(0));
            Assert.Equal(float.NegativeInfinity, _json.Get<float>(1));
        }

        Assert.Equal(float.PositiveInfinity, _json.Get<float>(2));
        Assert.Equal(float.NegativeInfinity, _json.Get<float>(3));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultDecimalKeepsTheRoundTripDigits()
    {
        _standard.Bind(Doubles(Math.PI, PastMantissa, 1e-300, 1e15, 1e300, double.NaN, double.PositiveInfinity));

        Assert.Equal(3.141592653589793m, _standard.Get<decimal>(0));
        Assert.NotEqual((decimal)Math.PI, _standard.Get<decimal>(0));
        Assert.Equal(9007199254740992m, _standard.Get<decimal>(1));
        Assert.Equal(0m, _standard.Get<decimal>(2));
        Assert.Equal(1000000000000000m, _standard.Get<decimal>(3));
        AssertFails(() => _standard.Get<decimal>(4), typeof(decimal));
        AssertFails(() => _standard.Get<decimal>(5), typeof(decimal));
        AssertFails(() => _standard.Get<decimal>(6), typeof(decimal));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowDecimalCastsTheDoubleWhenTheCastSucceeds()
    {
        _arrow.Bind(Doubles(Math.PI, PastMantissa, 1e-300, 1e300, double.NaN));

        var pi = Math.PI;
        var past = PastMantissa;
        Assert.Equal((decimal)pi, _arrow.Get<decimal>(0));
        Assert.Equal((decimal)past, _arrow.Get<decimal>(1));
        Assert.Equal(0m, _arrow.Get<decimal>(2));
        AssertFails(() => _arrow.Get<decimal>(3), typeof(decimal));
        AssertFails(() => _arrow.Get<decimal>(4), typeof(decimal));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonDecimalParsesTheRoundTripText()
    {
        _json.Bind(Doubles(OneAndAHalf, Math.PI, 1e15, 1e300, 1e-300, double.PositiveInfinity));

        Assert.Equal(1.5m, _json.Get<decimal>(0));
        Assert.Equal(3.141592653589793m, _json.Get<decimal>(1));
        Assert.Equal(1000000000000000m, _json.Get<decimal>(2));
        AssertFails(() => _json.Get<decimal>(3), typeof(decimal));
        Assert.Equal(0m, _json.Get<decimal>(4));
        AssertFails(() => _json.Get<decimal>(5), typeof(decimal));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultIntegersRequireAnIntegralValueInsideTheRange()
    {
        var alsoJsonShaped = new RealColumnConverter(new ConversionOptions(false, ResultShape.Json));
        foreach (var converter in new[] { _standard, alsoJsonShaped })
        {
            converter.Bind(Doubles(NegativeZero, 2d, OneAndAHalf, TwoAndAHalf, -TwoAndAHalf, 0.5, 255d, 256d, 2147483648d, 1e15, PastMantissa, 1e300, double.NaN, double.PositiveInfinity));

            Assert.Equal((short)0, converter.Get<short>(0));
            Assert.Equal(0, converter.Get<int>(0));
            Assert.Equal(0L, converter.Get<long>(0));
            Assert.Equal((byte)0, converter.Get<byte>(0));
            Assert.Equal((byte)2, converter.Get<byte>(1));
            Assert.Equal(2, converter.Get<int>(1));
            AssertFails(() => converter.Get<int>(2), typeof(int));
            AssertFails(() => converter.Get<short>(3), typeof(short));
            AssertFails(() => converter.Get<long>(4), typeof(long));
            AssertFails(() => converter.Get<byte>(5), typeof(byte));
            Assert.Equal((byte)255, converter.Get<byte>(6));
            AssertFails(() => converter.Get<byte>(7), typeof(byte));
            Assert.Equal(256, converter.Get<int>(7));
            AssertFails(() => converter.Get<int>(8), typeof(int));
            Assert.Equal(2147483648L, converter.Get<long>(8));
            Assert.Equal(1000000000000000L, converter.Get<long>(9));
            Assert.Equal(9007199254740992L, converter.Get<long>(10));
            AssertFails(() => converter.Get<long>(11), typeof(long));
            AssertFails(() => converter.Get<int>(12), typeof(int));
            AssertFails(() => converter.Get<short>(13), typeof(short));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IntegersAcceptTheirRangeEdgesAndRejectOnePastThemInEveryMode()
    {
        var belowTwoToThe63 = BitConverter.Int64BitsToDouble(BitConverter.DoubleToInt64Bits(TwoToThe63) - 1);
        foreach (var converter in new[] { _standard, _json, _arrow })
        {
            converter.Bind(Doubles(short.MinValue, short.MaxValue, short.MinValue - 1d, short.MaxValue + 1d, int.MinValue, int.MaxValue, int.MinValue - 1d, int.MaxValue + 1d, -TwoToThe63, TwoToThe63, belowTwoToThe63, -1d, 0d, 255d, 256d));

            Assert.Equal(short.MinValue, converter.Get<short>(0));
            Assert.Equal(short.MaxValue, converter.Get<short>(1));
            AssertFails(() => converter.Get<short>(2), typeof(short));
            AssertFails(() => converter.Get<short>(3), typeof(short));
            Assert.Equal(int.MinValue, converter.Get<int>(4));
            Assert.Equal(int.MaxValue, converter.Get<int>(5));
            AssertFails(() => converter.Get<int>(6), typeof(int));
            AssertFails(() => converter.Get<int>(7), typeof(int));
            Assert.Equal(long.MinValue, converter.Get<long>(8));
            AssertFails(() => converter.Get<long>(9), typeof(long));
            Assert.Equal(9223372036854774784L, converter.Get<long>(10));
            AssertFails(() => converter.Get<byte>(11), typeof(byte));
            Assert.Equal((byte)0, converter.Get<byte>(12));
            Assert.Equal(byte.MaxValue, converter.Get<byte>(13));
            AssertFails(() => converter.Get<byte>(14), typeof(byte));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowIntegersRoundHalfToEvenAndGetByteFollowsTheDefault()
    {
        _arrow.Bind(Doubles(0.5, OneAndAHalf, TwoAndAHalf, -OneAndAHalf, -TwoAndAHalf, 255d, 256d, 1e300, double.NaN, double.PositiveInfinity));

        Assert.Equal((short)0, _arrow.Get<short>(0));
        Assert.Equal(2, _arrow.Get<int>(1));
        Assert.Equal(2, _arrow.Get<int>(2));
        Assert.Equal(-2, _arrow.Get<int>(3));
        Assert.Equal(-2L, _arrow.Get<long>(4));
        AssertFails(() => _arrow.Get<byte>(0), typeof(byte));
        Assert.Equal((byte)255, _arrow.Get<byte>(5));
        Assert.Equal(256, _arrow.Get<int>(6));
        AssertFails(() => _arrow.Get<long>(7), typeof(long));
        AssertFails(() => _arrow.Get<int>(8), typeof(int));
        AssertFails(() => _arrow.Get<short>(9), typeof(short));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonIntegersFollowTheDefault()
    {
        _json.Bind(Doubles(NegativeZero, 2d, OneAndAHalf, 255d, 256d, 2147483648d, 1e15, 1e300, double.PositiveInfinity, double.NaN));

        Assert.Equal((byte)0, _json.Get<byte>(0));
        Assert.Equal((byte)2, _json.Get<byte>(1));
        AssertFails(() => _json.Get<int>(2), typeof(int));
        AssertFails(() => _json.Get<byte>(2), typeof(byte));
        Assert.Equal((byte)255, _json.Get<byte>(3));
        AssertFails(() => _json.Get<byte>(4), typeof(byte));
        Assert.Equal(256, _json.Get<short>(4));
        Assert.Equal(2147483648L, _json.Get<long>(5));
        AssertFails(() => _json.Get<int>(5), typeof(int));
        Assert.Equal(1000000000000000L, _json.Get<long>(6));
        AssertFails(() => _json.Get<long>(7), typeof(long));
        AssertFails(() => _json.Get<int>(8), typeof(int));
        AssertFails(() => _json.Get<short>(9), typeof(short));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultStringIsTheInvariantRoundTripForm()
    {
        CultureInfo.CurrentCulture = TestCultures.UnicodeMinus();
        _standard.Bind(Doubles(0d, NegativeZero, 0.1, OneAndAHalf, -TwoAndAHalf, 1e15, 1e300, 1e-300, double.NaN, double.PositiveInfinity, double.NegativeInfinity));

        Assert.Equal("0", _standard.Get<string>(0));
        Assert.Equal("-0", _standard.Get<string>(1));
        Assert.Equal("0.1", _standard.Get<string>(2));
        Assert.Equal("1.5", _standard.Get<string>(3));
        Assert.Equal("-2.5", _standard.Get<string>(4));
        Assert.Equal("1000000000000000", _standard.Get<string>(5));
        Assert.Equal("1E+300", _standard.Get<string>(6));
        Assert.Equal("1E-300", _standard.Get<string>(7));
        Assert.Equal("NaN", _standard.Get<string>(8));
        Assert.Equal("Infinity", _standard.Get<string>(9));
        Assert.Equal("-Infinity", _standard.Get<string>(10));
        Assert.Equal(Encoding.UTF8.GetBytes("-2.5"), Bytes(_standard, 4));
        Assert.Equal(Encoding.UTF8.GetBytes("Infinity"), Bytes(_standard, 9));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonStringIsTheSameRoundTripForm()
    {
        _json.Bind(Doubles(1e300, double.PositiveInfinity, NegativeZero));

        Assert.Equal("1E+300", _json.Get<string>(0));
        Assert.Equal("Infinity", _json.Get<string>(1));
        Assert.Equal("-0", _json.Get<string>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonTextIgnoresTheCurrentCulture()
    {
        var culture = TestCultures.UnicodeMinus();
        culture.NumberFormat.NumberDecimalSeparator = ",";
        culture.NumberFormat.NumberGroupSeparator = ".";
        culture.NumberFormat.PositiveInfinitySymbol = "\u221E";
        CultureInfo.CurrentCulture = culture;
        _json.Bind(Doubles(-TwoAndAHalf, OneAndAHalf, double.PositiveInfinity, NegativeZero, 1e15));

        Assert.Equal("-2.5", _json.Get<string>(0));
        Assert.Equal(Encoding.UTF8.GetBytes("-2.5"), Bytes(_json, 0));
        Assert.Equal(-2.5m, _json.Get<decimal>(0));
        Assert.Equal('-', _json.Get<char>(0));
        Assert.Equal("1.5", _json.Get<string>(1));
        Assert.Equal(1.5m, _json.Get<decimal>(1));
        Assert.True(_json.Get<bool>(1));
        Assert.Equal("Infinity", _json.Get<string>(2));
        Assert.Equal('I', _json.Get<char>(2));
        Assert.Equal("-0", _json.Get<string>(3));
        Assert.Equal("1000000000000000", _json.Get<string>(4));
        Assert.Equal(1000000000000000L, _json.Get<long>(4));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowStringUsesTheCurrentCultureAndBytesUseAscii()
    {
        var culture = TestCultures.UnicodeMinus();
        culture.NumberFormat.PositiveInfinitySymbol = "\u221E";
        culture.NumberFormat.NegativeInfinitySymbol = "-\u221E";
        CultureInfo.CurrentCulture = culture;
        _arrow.Bind(Doubles(-TwoAndAHalf, double.PositiveInfinity, double.NegativeInfinity, NegativeZero));

        Assert.Equal("\u22122.5", _arrow.Get<string>(0));
        Assert.Equal("\u221E", _arrow.Get<string>(1));
        Assert.Equal("-\u221E", _arrow.Get<string>(2));
        Assert.Equal(RuntimeNumbers.NegativeZeroText(culture), _arrow.Get<string>(3));
        Assert.Equal(new byte[] { 0x3F, (byte)'2', (byte)'.', (byte)'5' }, Bytes(_arrow, 0));
        Assert.Equal(new byte[] { 0x3F }, Bytes(_arrow, 1));
        Assert.Equal(new byte[] { (byte)'-', 0x3F }, Bytes(_arrow, 2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultBooleanIsFalseForZeroAndTrueForEveryOtherNumber()
    {
        _standard.Bind(Doubles(0d, NegativeZero, 0.1, 0.5, OneAndAHalf, TwoAndAHalf, -TwoAndAHalf, 255d, double.PositiveInfinity, double.NegativeInfinity, double.NaN));

        Assert.False(_standard.Get<bool>(0));
        Assert.False(_standard.Get<bool>(1));
        Assert.True(_standard.Get<bool>(2));
        Assert.True(_standard.Get<bool>(3));
        Assert.True(_standard.Get<bool>(4));
        Assert.True(_standard.Get<bool>(5));
        Assert.True(_standard.Get<bool>(6));
        Assert.True(_standard.Get<bool>(7));
        Assert.True(_standard.Get<bool>(8));
        Assert.True(_standard.Get<bool>(9));
        ConversionAssert.Fails(() => _standard.Get<bool>(10), "REAL", typeof(bool));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonBooleanReadsTheFirstCharacterAndOldArrowFollowsTheDefault()
    {
        _json.Bind(Doubles(0d, 0.5, OneAndAHalf, TwoAndAHalf, 255d, double.PositiveInfinity, double.NaN));
        Assert.False(_json.Get<bool>(0));
        Assert.False(_json.Get<bool>(1));
        Assert.True(_json.Get<bool>(2));
        Assert.False(_json.Get<bool>(3));
        Assert.False(_json.Get<bool>(4));
        Assert.False(_json.Get<bool>(5));
        Assert.False(_json.Get<bool>(6));

        _arrow.Bind(Doubles(0d, OneAndAHalf));
        Assert.False(_arrow.Get<bool>(0));
        Assert.True(_arrow.Get<bool>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultCharIsAConversionErrorForEveryValueIncludingZero()
    {
        _standard.Bind(Doubles(0d, OneAndAHalf, double.PositiveInfinity));

        ConversionAssert.Fails(() => _standard.Get<char>(0), "REAL", typeof(char));
        ConversionAssert.Fails(() => _standard.Get<char>(1), "REAL", typeof(char));
        ConversionAssert.Fails(() => _standard.Get<char>(2), "REAL", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonCharIsTheFirstCharacterAndOldArrowFollowsTheDefault()
    {
        _json.Bind(Doubles(0d, OneAndAHalf, -TwoAndAHalf, double.PositiveInfinity, double.NegativeInfinity));
        Assert.Equal('0', _json.Get<char>(0));
        Assert.Equal('1', _json.Get<char>(1));
        Assert.Equal('-', _json.Get<char>(2));
        Assert.Equal('I', _json.Get<char>(3));
        Assert.Equal('-', _json.Get<char>(4));

        _arrow.Bind(Doubles(0d));
        ConversionAssert.Fails(() => _arrow.Get<char>(0), "REAL", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidDateTimeAndTimeSpanAreConversionErrorsAndNullIsTheNullError()
    {
        foreach (var converter in new[] { _standard, _json, _arrow })
        {
            converter.Bind(NullableDoubles(OneAndAHalf, null));

            Assert.Equal("[value hidden]", ConversionAssert.Fails(() => converter.Get<Guid>(0), "REAL", typeof(Guid)).Args[0]);
            Assert.Equal("[value hidden]", ConversionAssert.Fails(() => converter.Get<DateTime>(0), "REAL", typeof(DateTime)).Args[0]);
            Assert.Equal("[value hidden]", ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), "REAL", typeof(TimeSpan)).Args[0]);
            ConversionAssert.FailsForNull(() => converter.Get<Guid>(1), "REAL", typeof(Guid));
            ConversionAssert.FailsForNull(() => converter.Get<DateTime>(1), "REAL", typeof(DateTime));
            ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(1), "REAL", typeof(TimeSpan));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StructuredGettersAreConversionErrorsOnTheConverter()
    {
        _standard.Bind(Doubles(OneAndAHalf));

        ConversionAssert.Fails(() => _standard.Get<int[]>(0), "REAL", typeof(int[]));
        ConversionAssert.Fails(() => _standard.Get<Dictionary<string, string>>(0), "REAL", typeof(Dictionary<string, string>));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsTheNullErrorForEveryTypedGetterAndGetBytesFollowsTheMode()
    {
        foreach (var converter in new[] { _standard, _json, _arrow })
        {
            converter.Bind(NullDouble());
            Assert.True(converter.IsNull(0));
            Assert.Same(DBNull.Value, converter.GetValue(0));
            Assert.Null(converter.Get<string>(0));
            ConversionAssert.FailsForNull(() => converter.Get<double>(0), "REAL", typeof(double));
            ConversionAssert.FailsForNull(() => converter.Get<float>(0), "REAL", typeof(float));
            ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "REAL", typeof(decimal));
            ConversionAssert.FailsForNull(() => converter.Get<long>(0), "REAL", typeof(long));
            ConversionAssert.FailsForNull(() => converter.Get<int>(0), "REAL", typeof(int));
            ConversionAssert.FailsForNull(() => converter.Get<short>(0), "REAL", typeof(short));
            ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "REAL", typeof(byte));
            ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "REAL", typeof(bool));
            ConversionAssert.FailsForNull(() => converter.Get<char>(0), "REAL", typeof(char));
            ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "REAL", typeof(Guid));
            ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "REAL", typeof(DateTime));
            ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "REAL", typeof(TimeSpan));
        }

        _standard.Bind(NullDouble());
        ConversionAssert.FailsForNull(() => _standard.GetBytes(0, 0, null, 0, 0), "REAL", typeof(byte[]));

        _json.Bind(NullDouble());
        ConversionAssert.FailsForNull(() => _json.GetBytes(0, 0, null, 0, 0), "REAL", typeof(byte[]));
        ConversionAssert.FailsForNull(() => _json.GetChars(0, 0, null, 0, 0), "REAL", typeof(char[]));

        _arrow.Bind(NullDouble());
        Assert.Equal(0, _arrow.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0, _arrow.GetChars(0, 0, null, 0, 0));
        Assert.Throws<ArgumentException>(() => _arrow.GetBytes(0, 1, new byte[1], 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnArrowTypeSfCoreDoesNotSendForRealIsAnInternalError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => _standard.Bind(new Int64Array.Builder().Append(1).Build()));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static void AssertFails(Func<object?> read, Type target)
    {
        ConversionAssert.Fails(read, "REAL", target);
    }

    private static byte[] Bytes(RealColumnConverter converter, int row)
    {
        var length = checked((int)converter.GetBytes(row, 0, null, 0, 0));
        var bytes = new byte[length];
        Assert.Equal(length, converter.GetBytes(row, 0, bytes, 0, length));
        return bytes;
    }

    private static DoubleArray Doubles(params double[] values)
    {
        var builder = new DoubleArray.Builder();
        foreach (var value in values)
            builder.Append(value);

        return builder.Build();
    }

    private static DoubleArray NullableDoubles(params double?[] values)
    {
        var builder = new DoubleArray.Builder();
        foreach (var value in values)
        {
            if (value is { } number)
                builder.Append(number);
            else
                builder.AppendNull();
        }

        return builder.Build();
    }

    private static DoubleArray NullDouble()
    {
        var builder = new DoubleArray.Builder();
        builder.AppendNull();
        return builder.Build();
    }
}
