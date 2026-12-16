using System.Globalization;
using System.Numerics;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class FixedColumnConverterTest
{
    private const int ColumnScale = 2;
    private const string Default = "Default";
    private const string OldJson = "OldJson";
    private const string OldArrow = "OldArrow";

    private static readonly BigInteger TenToThe30 = BigInteger.Pow(10, 30);
    private static readonly BigInteger ThirtyTwoNines = BigInteger.Pow(10, 32) - 1;

    private readonly FixedColumnConverter _converter = new(0, ConversionOptions.Default);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ValueIsALongWhateverTheBatchWidth(string arrowType)
    {
        _converter.Bind(MinusFortyTwo(arrowType));

        var value = _converter.GetValue(0);

        Assert.Equal(-42L, Assert.IsType<long>(value));
        Assert.Equal(-42L, _converter.Get<long>(0));
        Assert.Equal(-42, _converter.Get<int>(0));
        Assert.Equal((short)-42, _converter.Get<short>(0));
        Assert.Equal(-42m, _converter.Get<decimal>(0));
        Assert.Equal(-42d, _converter.Get<double>(0));
        Assert.Equal(-42f, _converter.Get<float>(0));
        Assert.Equal("-42", _converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FieldTypeIsLong()
    {
        Assert.Equal(typeof(long), _converter.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueBeyondTheLongRangeIsADecimal()
    {
        var beyondLong = (decimal)long.MaxValue + 1;
        _converter.Bind(UnitBatches.Decimals(beyondLong));

        Assert.Equal(beyondLong, Assert.IsType<decimal>(_converter.GetValue(0)));
        Assert.Equal(beyondLong, _converter.Get<decimal>(0));
        Assert.Equal("9223372036854775808", _converter.Get<string>(0));
        ConversionAssert.Fails(() => _converter.Get<long>(0), "FIXED", typeof(long));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalBatchValueAtTheLongRangeLimitsIsALong()
    {
        var belowLong = (decimal)long.MinValue - 1;
        _converter.Bind(UnitBatches.Decimals(long.MaxValue, long.MinValue, belowLong));

        Assert.Equal(long.MaxValue, Assert.IsType<long>(_converter.GetValue(0)));
        Assert.Equal(long.MinValue, Assert.IsType<long>(_converter.GetValue(1)));
        Assert.Equal(belowLong, Assert.IsType<decimal>(_converter.GetValue(2)));
        Assert.Equal(long.MaxValue, _converter.Get<long>(0));
        Assert.Equal(long.MinValue, _converter.Get<long>(1));
        ConversionAssert.Fails(() => _converter.Get<long>(2), "FIXED", typeof(long));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValueBeyondTheDecimalRangeIsAConversionErrorExceptAsStringOrFloatingPoint()
    {
        var max = BigInteger.Pow(10, 38) - 1;
        _converter.Bind(UnitBatches.Int128(max, -max, 7));

        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => _converter.GetValue(0), "FIXED", typeof(object)).InnerException);
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => _converter.Get<decimal>(1), "FIXED", typeof(decimal)).InnerException);
        ConversionAssert.Fails(() => _converter.Get<long>(0), "FIXED", typeof(long));
        Assert.Equal(1e38, _converter.Get<double>(0), 1e24);
        Assert.Equal(-1e38f, _converter.Get<float>(1), 1e24f);
        Assert.Equal("99999999999999999999999999999999999999", _converter.Get<string>(0));
        Assert.Equal("-99999999999999999999999999999999999999", _converter.Get<string>(1));
        Assert.Equal("7", _converter.Get<string>(2));
        Assert.Equal(7L, _converter.GetValue(2));
        Assert.Equal(7d, _converter.Get<double>(2));
        Assert.Equal(7f, _converter.Get<float>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NarrowingGettersFailOutsideTheirRange()
    {
        _converter.Bind(UnitBatches.Int64((long)int.MaxValue + 1, short.MaxValue + 1, -1, 256));

        ConversionAssert.Fails(() => _converter.Get<int>(0), "FIXED", typeof(int));
        ConversionAssert.Fails(() => _converter.Get<short>(1), "FIXED", typeof(short));
        ConversionAssert.Fails(() => _converter.Get<byte>(2), "FIXED", typeof(byte));
        ConversionAssert.Fails(() => _converter.Get<byte>(3), "FIXED", typeof(byte));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NarrowingGettersReturnTheirRangeLimits()
    {
        _converter.Bind(UnitBatches.Int64(int.MaxValue, short.MinValue, byte.MaxValue));

        Assert.Equal(int.MaxValue, _converter.Get<int>(0));
        Assert.Equal(short.MinValue, _converter.Get<short>(1));
        Assert.Equal(byte.MaxValue, _converter.Get<byte>(2));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void IntegerGettersReturnTheirRangeLimitsAndFailOneBeyond(string arrowType)
    {
        Assert.Equal(long.MinValue, Read<long>(arrowType, 0, long.MinValue));
        Assert.Equal(long.MaxValue, Read<long>(arrowType, 0, long.MaxValue));
        Assert.Equal(int.MinValue, Read<int>(arrowType, 0, int.MinValue));
        Assert.Equal(int.MaxValue, Read<int>(arrowType, 0, int.MaxValue));
        Assert.Equal(short.MinValue, Read<short>(arrowType, 0, short.MinValue));
        Assert.Equal(short.MaxValue, Read<short>(arrowType, 0, short.MaxValue));
        Assert.Equal(byte.MinValue, Read<byte>(arrowType, 0, byte.MinValue));
        Assert.Equal(byte.MaxValue, Read<byte>(arrowType, 0, byte.MaxValue));
        ConversionAssert.Fails(() => Read<int>(arrowType, 0, (long)int.MinValue - 1), "FIXED", typeof(int));
        ConversionAssert.Fails(() => Read<int>(arrowType, 0, (long)int.MaxValue + 1), "FIXED", typeof(int));
        ConversionAssert.Fails(() => Read<short>(arrowType, 0, short.MinValue - 1), "FIXED", typeof(short));
        ConversionAssert.Fails(() => Read<short>(arrowType, 0, short.MaxValue + 1), "FIXED", typeof(short));
        ConversionAssert.Fails(() => Read<byte>(arrowType, 0, -1), "FIXED", typeof(byte));
        ConversionAssert.Fails(() => Read<byte>(arrowType, 0, byte.MaxValue + 1), "FIXED", typeof(byte));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledIntegerGettersReturnTheirRangeLimitsAndFailOneBeyond(string arrowType)
    {
        Assert.Equal(int.MinValue, Read<int>(arrowType, ColumnScale, int.MinValue * 100L));
        Assert.Equal(int.MaxValue, Read<int>(arrowType, ColumnScale, int.MaxValue * 100L));
        Assert.Equal(short.MinValue, Read<short>(arrowType, ColumnScale, short.MinValue * 100L));
        Assert.Equal(short.MaxValue, Read<short>(arrowType, ColumnScale, short.MaxValue * 100L));
        Assert.Equal(byte.MinValue, Read<byte>(arrowType, ColumnScale, 0));
        Assert.Equal(byte.MaxValue, Read<byte>(arrowType, ColumnScale, byte.MaxValue * 100L));
        Assert.Equal(long.MaxValue / 100, Read<long>(arrowType, ColumnScale, long.MaxValue / 100 * 100));
        ConversionAssert.Fails(() => Read<int>(arrowType, ColumnScale, ((long)int.MinValue - 1) * 100), "FIXED", typeof(int));
        ConversionAssert.Fails(() => Read<int>(arrowType, ColumnScale, ((long)int.MaxValue + 1) * 100), "FIXED", typeof(int));
        ConversionAssert.Fails(() => Read<short>(arrowType, ColumnScale, (short.MinValue - 1) * 100L), "FIXED", typeof(short));
        ConversionAssert.Fails(() => Read<short>(arrowType, ColumnScale, (short.MaxValue + 1) * 100L), "FIXED", typeof(short));
        ConversionAssert.Fails(() => Read<byte>(arrowType, ColumnScale, -100), "FIXED", typeof(byte));
        ConversionAssert.Fails(() => Read<byte>(arrowType, ColumnScale, (byte.MaxValue + 1) * 100L), "FIXED", typeof(byte));
        ConversionAssert.Fails(() => Read<long>(arrowType, ColumnScale, long.MaxValue), "FIXED", typeof(long));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledDecimalAtTheLongRangeLimitsKeepsEveryDigitAndTheScale(string arrowType)
    {
        var min = Read<decimal>(arrowType, ColumnScale, long.MinValue);
        var max = Read<decimal>(arrowType, ColumnScale, long.MaxValue);

        Assert.Equal(decimal.Parse("-92233720368547758.08", CultureInfo.InvariantCulture), min);
        Assert.Equal(decimal.Parse("92233720368547758.07", CultureInfo.InvariantCulture), max);
        Assert.Equal(ColumnScale, DecimalScale(min));
        Assert.Equal(ColumnScale, DecimalScale(max));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaledDecimalJustOutsideTheLongRangeKeepsEveryDigitAndTheScale()
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(UnitBatches.Int128((BigInteger)long.MinValue - 1, (BigInteger)long.MaxValue + 1));

        Assert.Equal(decimal.Parse("-92233720368547758.09", CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        Assert.Equal(decimal.Parse("92233720368547758.08", CultureInfo.InvariantCulture), converter.Get<decimal>(1));
        Assert.Equal(ColumnScale, DecimalScale(converter.Get<decimal>(1)));
        Assert.Equal("92233720368547758.08", converter.Get<string>(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void StringUsesTheInvariantCultureWhateverTheCurrentCulture(string arrowType)
    {
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = TestCultures.UnicodeMinus();
        try
        {
            _converter.Bind(MinusFortyTwo(arrowType));

            Assert.Equal("-42", _converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void NullIsDbNullAndEveryTypedGetterReportsAConversionError(string arrowType)
    {
        _converter.Bind(NullBatch(arrowType));

        AssertNullRow(_converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledNullIsDbNullAndEveryTypedGetterReportsAConversionError(string arrowType)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(NullBatch(arrowType));

        AssertNullRow(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConversionsANumberDoesNotSupportAreConversionErrors()
    {
        _converter.Bind(UnitBatches.Int64(1));

        AssertNotSupportedForAValue(() => _converter.Get<Guid>(0), typeof(Guid));
        AssertNotSupportedForAValue(() => _converter.Get<DateTime>(0), typeof(DateTime));
        AssertNotSupportedForAValue(() => _converter.Get<TimeSpan>(0), typeof(TimeSpan));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldConversionsReportTheSameErrorsForConversionsANumberDoesNotSupport()
    {
        foreach (var shape in new[] { ResultShape.Json, ResultShape.Arrow })
        {
            var converter = new FixedColumnConverter(0, OldConversions(shape));
            converter.Bind(UnitBatches.Int64(1, null));

            AssertNotSupportedForAValue(() => converter.Get<Guid>(0), typeof(Guid));
            AssertNotSupportedForAValue(() => converter.Get<DateTime>(0), typeof(DateTime));
            AssertNotSupportedForAValue(() => converter.Get<TimeSpan>(0), typeof(TimeSpan));
            ConversionAssert.FailsForNull(() => converter.Get<Guid>(1), "FIXED", typeof(Guid));
            ConversionAssert.FailsForNull(() => converter.Get<DateTime>(1), "FIXED", typeof(DateTime));
            ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(1), "FIXED", typeof(TimeSpan));
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RebindingFollowsTheNewBatchWidth()
    {
        _converter.Bind(new Int8Array.Builder().Append(7).Build());
        Assert.Equal(7L, _converter.GetValue(0));

        _converter.Bind(UnitBatches.Decimals((decimal)long.MaxValue + 1));
        Assert.IsType<decimal>(_converter.GetValue(0));

        _converter.Bind(UnitBatches.Int64(8));
        Assert.Equal(8L, _converter.GetValue(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnArrowTypeSfCoreDoesNotSendForFixedIsAnInternalError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => _converter.Bind(UnitBatches.Strings("1")));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8", 1L, true)]
    [InlineData("Int16", 0L, false)]
    [InlineData("Int32", -1L, true)]
    [InlineData("Int64", 255L, true)]
    [InlineData("Decimal128", 10L, true)]
    public void BooleanIsFalseOnlyForZeroAndCharIsAConversionError(string arrowType, long coefficient, bool expectedBoolean)
    {
        _converter.Bind(Coefficient(arrowType, coefficient));

        Assert.Equal(expectedBoolean, _converter.Get<bool>(0));
        ConversionAssert.Fails(() => _converter.Get<char>(0), "FIXED", typeof(char));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void BytesAndCharsFollowTheDigitText(string arrowType)
    {
        _converter.Bind(Coefficient(arrowType, 42));

        var bytes = new byte[2];
        Assert.Equal(2, _converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(2, _converter.GetBytes(0, 0, bytes, 0, 2));
        Assert.Equal(new[] { (byte)'4', (byte)'2' }, bytes);
        var chars = new char[2];
        Assert.Equal(2, _converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(2, _converter.GetChars(0, 0, chars, 0, 2));
        Assert.Equal(new[] { '4', '2' }, chars);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BytesAndCharsOfTwoHundredFiftyFiveCopyTheAsciiDigits()
    {
        _converter.Bind(UnitBatches.Int64(255));

        var bytes = new byte[4];
        Assert.Equal(3, _converter.GetBytes(0, 0, bytes, 0, 3));
        Assert.Equal(new[] { (byte)'2', (byte)'5', (byte)'5' }, new[] { bytes[0], bytes[1], bytes[2] });
        Assert.Equal(2, _converter.GetBytes(0, 1, bytes, 1, 2));
        Assert.Equal((byte)'5', bytes[1]);
        Assert.Equal((byte)'5', bytes[2]);
        Assert.Equal(0, _converter.GetBytes(0, 3, bytes, 0, 1));
        Assert.Throws<ArgumentException>(() => _converter.GetBytes(0, 4, bytes, 0, 1));

        var chars = new char[4];
        Assert.Equal(3, _converter.GetChars(0, 0, chars, 0, 3));
        Assert.Equal(new[] { '2', '5', '5' }, new[] { chars[0], chars[1], chars[2] });
        Assert.Equal(0, _converter.GetChars(0, 3, chars, 0, 1));
        Assert.Throws<ArgumentException>(() => _converter.GetChars(0, 4, chars, 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BooleanIsTrueForANonZeroValueOutsideLong()
    {
        _converter.Bind(UnitBatches.Int128(BigInteger.Pow(10, 28)));

        Assert.True(_converter.Get<bool>(0));
        ConversionAssert.Fails(() => _converter.Get<char>(0), "FIXED", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleAndFloatParseDigitsOutsideTheDecimalRange()
    {
        _converter.Bind(UnitBatches.Int128(TenToThe30, -TenToThe30));

        Assert.Equal(1E+30, _converter.Get<double>(0));
        Assert.Equal(-1E+30, _converter.Get<double>(1));
        Assert.Equal(1E+30f, _converter.Get<float>(0));
        Assert.Equal(-1E+30f, _converter.Get<float>(1));
        Assert.Equal(TenToThe30.ToString(CultureInfo.InvariantCulture), _converter.Get<string>(0));
        Assert.Equal("-" + TenToThe30.ToString(CultureInfo.InvariantCulture), _converter.Get<string>(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int8")]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledTextAndDecimalKeepTheColumnScale(string arrowType)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, 100));

        Assert.Equal(typeof(decimal), converter.FieldType);
        var value = Assert.IsType<decimal>(converter.GetValue(0));
        Assert.Equal(1.00m, value);
        Assert.Equal(ColumnScale, DecimalScale(value));
        Assert.Equal(1.00m, converter.Get<decimal>(0));
        Assert.Equal(ColumnScale, DecimalScale(converter.Get<decimal>(0)));
        Assert.Equal("1.00", converter.Get<string>(0));
        Assert.Equal(1d, converter.Get<double>(0));
        Assert.Equal(1f, converter.Get<float>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void Decimal128AtScaleTwoUsesTheArrowCoefficientAndAnIntegerBatchUsesTheRawCoefficient()
    {
        var fromDecimal128 = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        fromDecimal128.Bind(Decimal128AtScale(1.50m));

        Assert.Equal("1.50", fromDecimal128.Get<string>(0));
        Assert.Equal(1.50m, fromDecimal128.Get<decimal>(0));
        Assert.Equal(ColumnScale, DecimalScale(fromDecimal128.Get<decimal>(0)));

        var fromInt64 = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        fromInt64.Bind(UnitBatches.Int64(150));

        Assert.Equal("1.50", fromInt64.Get<string>(0));
        Assert.Equal(1.50m, fromInt64.Get<decimal>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledOneAndAHalfKeepsTwoDigitsAfterThePoint(string arrowType)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, 150));

        Assert.Equal("1.50", converter.Get<string>(0));
        var bytes = new byte[4];
        Assert.Equal(4, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(4, converter.GetBytes(0, 0, bytes, 0, 4));
        Assert.Equal(new[] { (byte)'1', (byte)'.', (byte)'5', (byte)'0' }, bytes);
        var chars = new char[4];
        Assert.Equal(4, converter.GetChars(0, 0, chars, 0, 4));
        Assert.Equal("1.50", new string(chars));
        var value = converter.Get<decimal>(0);
        Assert.Equal(1.50m, value);
        Assert.Equal(ColumnScale, DecimalScale(value));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int16", 150L)]
    [InlineData("Int32", 250L)]
    [InlineData("Int64", -250L)]
    [InlineData("Decimal128", 199L)]
    public void ScaledIntegerGettersFailWhenTheValueHasAFraction(string arrowType, long coefficient)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, coefficient));

        ConversionAssert.Fails(() => converter.Get<long>(0), "FIXED", typeof(long));
        ConversionAssert.Fails(() => converter.Get<int>(0), "FIXED", typeof(int));
        ConversionAssert.Fails(() => converter.Get<short>(0), "FIXED", typeof(short));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "FIXED", typeof(byte));
    }

    [InlineData("Int8", 100L, 1L)]
    [InlineData("Int64", 0L, 0L)]
    [InlineData("Int32", 200L, 2L)]
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    public void ScaledIntegerGettersReturnAnExactInteger(string arrowType, long coefficient, long expected)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, coefficient));

        Assert.Equal(expected, converter.Get<long>(0));
        Assert.Equal((int)expected, converter.Get<int>(0));
        Assert.Equal((short)expected, converter.Get<short>(0));
        Assert.Equal((byte)expected, converter.Get<byte>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int16")]
    [InlineData("Int32")]
    [InlineData("Int64")]
    [InlineData("Decimal128")]
    public void ScaledByteGetterFailsWhenTheValueHasAFraction(string arrowType)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, -250));

        ConversionAssert.Fails(() => converter.Get<long>(0), "FIXED", typeof(long));
        ConversionAssert.Fails(() => converter.Get<byte>(0), "FIXED", typeof(byte));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Int16", 150L, true)]
    [InlineData("Int32", 250L, true)]
    [InlineData("Int64", -250L, true)]
    [InlineData("Decimal128", 0L, false)]
    [InlineData("Int8", 100L, true)]
    public void ScaledBooleanIsFalseOnlyForZero(string arrowType, long coefficient, bool expectedBoolean)
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, coefficient));

        Assert.Equal(expectedBoolean, converter.Get<bool>(0));
        ConversionAssert.Fails(() => converter.Get<char>(0), "FIXED", typeof(char));
        if (coefficient == 0)
            Assert.Equal("0.00", converter.Get<string>(0));
        if (coefficient == -250)
            Assert.Equal("-2.50", converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaledStringUsesTheInvariantCultureWhateverTheCurrentCulture()
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = TestCultures.UnicodeMinus();
        try
        {
            converter.Bind(UnitBatches.Int64(-150));

            Assert.Equal("-1.50", converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonUsesTheInvariantCultureAndOldArrowTextTheCurrentCulture()
    {
        var culture = (CultureInfo)TestCultures.UnicodeMinus().Clone();
        culture.NumberFormat.NumberDecimalSeparator = ",";
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = culture;
        try
        {
            var json = new FixedColumnConverter(ColumnScale, OldConversions(ResultShape.Json));
            json.Bind(UnitBatches.Int64(-150));
            Assert.Equal("-1.50", json.Get<string>(0));
            Assert.Equal(-1.50m, json.Get<decimal>(0));
            Assert.Equal(-1.5d, json.Get<double>(0));
            Assert.Equal('-', json.Get<char>(0));

            var arrow = new FixedColumnConverter(ColumnScale, OldConversions(ResultShape.Arrow));
            arrow.Bind(UnitBatches.Int64(-150));
            Assert.Equal("\u22121,5", arrow.Get<string>(0));
            Assert.Equal(-1.5d, arrow.Get<double>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalScaleAtTheDecimalLimitIsKeptAndAboveItRoundsToTwentyEight()
    {
        var atLimit = new FixedColumnConverter(28, ConversionOptions.Default);
        atLimit.Bind(UnitBatches.Int64(1));
        var value = atLimit.Get<decimal>(0);
        Assert.Equal("0." + new string('0', 27) + "1", atLimit.Get<string>(0));
        Assert.Equal(28, DecimalScale(value));

        var pastLimit = new FixedColumnConverter(29, ConversionOptions.Default);
        pastLimit.Bind(UnitBatches.Int64(1));
        Assert.Equal("0." + new string('0', 28) + "1", pastLimit.Get<string>(0));
        var rounded = pastLimit.Get<decimal>(0);
        Assert.Equal(0m, rounded);
        Assert.Equal(28, DecimalScale(rounded));
        Assert.Equal(rounded, Assert.IsType<decimal>(pastLimit.GetValue(0)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaleAboveTwentyEightRoundsTheDecimalHalfToEven()
    {
        var half = new FixedColumnConverter(30, ConversionOptions.Default);
        half.Bind(UnitBatches.Int128(5 * BigInteger.Pow(10, 29)));
        Assert.Equal("0.5" + new string('0', 29), half.Get<string>(0));
        var halfValue = half.Get<decimal>(0);
        Assert.Equal(0.5m, halfValue);
        Assert.Equal(28, DecimalScale(halfValue));
        Assert.Equal(0.5, half.Get<double>(0));

        var midpoint = BigInteger.Pow(10, 29) + 5;
        var tie = new FixedColumnConverter(29, ConversionOptions.Default);
        tie.Bind(UnitBatches.Int128(midpoint));
        Assert.Equal("1." + new string('0', 28) + "5", tie.Get<string>(0));
        var tieValue = tie.Get<decimal>(0);
        Assert.Equal(1m, tieValue);
        Assert.Equal(28, DecimalScale(tieValue));

        var negative = new FixedColumnConverter(29, ConversionOptions.Default);
        negative.Bind(UnitBatches.Int128(-midpoint));
        var negativeValue = negative.Get<decimal>(0);
        Assert.Equal(-1m, negativeValue);
        Assert.Equal(28, DecimalScale(negativeValue));

        var severalDigits = new FixedColumnConverter(30, ConversionOptions.Default);
        severalDigits.Bind(UnitBatches.Int128(5 * BigInteger.Pow(10, 29) + 149));
        var severalDigitsValue = severalDigits.Get<decimal>(0);
        Assert.Equal(decimal.Parse("0.5" + new string('0', 26) + "1", CultureInfo.InvariantCulture), severalDigitsValue);
        Assert.Equal(28, DecimalScale(severalDigitsValue));

        var one = new FixedColumnConverter(37, ConversionOptions.Default);
        one.Bind(UnitBatches.Int128(BigInteger.Pow(10, 37)));
        Assert.Equal("1." + new string('0', 37), one.Get<string>(0));
        var oneValue = one.Get<decimal>(0);
        Assert.Equal(1m, oneValue);
        Assert.Equal(28, DecimalScale(oneValue));
        Assert.Equal(oneValue, Assert.IsType<decimal>(one.GetValue(0)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaleNineMagnitudeOutsideDecimalIsTextAndDouble()
    {
        var coefficient = BigInteger.Parse(new string('9', 29) + new string('0', 9), CultureInfo.InvariantCulture);
        var converter = new FixedColumnConverter(9, ConversionOptions.Default);
        converter.Bind(UnitBatches.Int128(coefficient));
        var text = new string('9', 29) + ".000000000";

        Assert.Equal(text, converter.Get<string>(0));
        Assert.Equal(1E+29, converter.Get<double>(0));
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<decimal>(0), "FIXED", typeof(decimal)).InnerException);
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.GetValue(0), "FIXED", typeof(object)).InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaledValueWhoseCoefficientDoesNotFitInDecimalDropsTrailingZeros()
    {
        var converter = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
        converter.Bind(UnitBatches.Int128(TenToThe30));

        AssertDecimal(1e28m, 0, converter.GetValue(0));
        Assert.Equal(1e28m, converter.Get<decimal>(0));
        Assert.Equal("1" + new string('0', 28) + ".00", converter.Get<string>(0));
        Assert.Equal(1E+28, converter.Get<double>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalMaxCoefficientRoundTripsAtScaleZero()
    {
        _converter.Bind(UnitBatches.Int128((BigInteger)decimal.MaxValue));

        Assert.Equal(decimal.MaxValue, _converter.Get<decimal>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonKeepsTheColumnScaleAndIntegerGettersFollowTheDefault()
    {
        var converter = new FixedColumnConverter(ColumnScale, OldConversions(ResultShape.Json));
        converter.Bind(UnitBatches.Int64(150, 200, 0));

        Assert.Equal("1.50", converter.Get<string>(0));
        Assert.Equal(ColumnScale, DecimalScale(converter.Get<decimal>(0)));
        Assert.Equal('1', converter.Get<char>(0));
        Assert.True(converter.Get<bool>(0));
        ConversionAssert.Fails(() => converter.Get<long>(0), "FIXED", typeof(long));
        Assert.Equal(2L, converter.Get<long>(1));
        Assert.Equal((byte)0, converter.Get<byte>(2));
        Assert.False(converter.Get<bool>(2));
        Assert.Equal('0', converter.Get<char>(2));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowDropsTrailingZerosAndTruncatesIntegers()
    {
        var converter = new FixedColumnConverter(ColumnScale, OldConversions(ResultShape.Arrow));
        converter.Bind(UnitBatches.Int64(150, 200, 0, -250));

        Assert.Equal("1.5", converter.Get<string>(0));
        Assert.Equal(1, DecimalScale(converter.Get<decimal>(0)));
        Assert.Equal(1L, converter.Get<long>(0));
        Assert.Equal(2L, converter.Get<long>(1));
        Assert.Equal("2", converter.Get<string>(1));
        Assert.Equal(0L, converter.Get<long>(2));
        Assert.Equal("0", converter.Get<string>(2));
        Assert.Equal(-2L, converter.Get<long>(3));
        ConversionAssert.Fails(() => converter.Get<byte>(3), "FIXED", typeof(byte));
        Assert.True(converter.Get<bool>(0));
        ConversionAssert.Fails(() => converter.Get<char>(0), "FIXED", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextUsesTheCurrentCultureAndDefaultTextStaysInvariant()
    {
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            var oldArrow = new FixedColumnConverter(ColumnScale, OldConversions(ResultShape.Arrow));
            oldArrow.Bind(UnitBatches.Int64(150));
            var defaultMode = new FixedColumnConverter(ColumnScale, ConversionOptions.Default);
            defaultMode.Bind(UnitBatches.Int64(150));

            Assert.Equal("1,5", oldArrow.Get<string>(0));
            Assert.Equal("1.50", defaultMode.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowDecimal128InsideLongIsADecimal()
    {
        var converter = new FixedColumnConverter(0, OldConversions(ResultShape.Arrow));
        converter.Bind(UnitBatches.Decimals(42m));

        Assert.Equal(42m, Assert.IsType<decimal>(converter.GetValue(0)));
        Assert.Equal(42L, converter.Get<long>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonGetValueOutsideLongReturnsADecimal()
    {
        var beyondLong = (decimal)long.MaxValue + 1;
        var converter = new FixedColumnConverter(0, OldConversions(ResultShape.Json));
        converter.Bind(UnitBatches.Decimals(beyondLong));

        Assert.Equal(beyondLong, Assert.IsType<decimal>(converter.GetValue(0)));
        Assert.Equal(beyondLong, converter.Get<decimal>(0));
        Assert.False(converter.Get<bool>(0));
        Assert.Equal('9', converter.Get<char>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowOutsideDecimalFollowsTheDefault()
    {
        var max = BigInteger.Pow(10, 38) - 1;
        var converter = new FixedColumnConverter(0, OldConversions(ResultShape.Arrow));
        converter.Bind(UnitBatches.Int128(max));

        var text = max.ToString(CultureInfo.InvariantCulture);

        Assert.False(converter.IsDbNull(0));
        ConversionAssert.Fails(() => converter.GetValue(0), "FIXED", typeof(object));
        Assert.Equal(double.Parse(text, CultureInfo.InvariantCulture), converter.Get<double>(0));
        Assert.Equal(text.Length, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(text.Length, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(text, converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonScaleAboveTwentyEightWhenThePartsFitInLongFollowsTheDefault()
    {
        var converter = new FixedColumnConverter(37, OldConversions(ResultShape.Json));
        converter.Bind(UnitBatches.Int128(BigInteger.Pow(10, 37)));

        Assert.Equal(1m, converter.Get<decimal>(0));
        Assert.Equal(1m, Assert.IsType<decimal>(converter.GetValue(0)));
        Assert.Equal("1." + new string('0', 37), converter.Get<string>(0));
        Assert.Equal(1d, converter.Get<double>(0));
        Assert.Equal(1L, converter.Get<long>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowIntegerBatchAboveScaleTwentyEightFollowsTheDefault()
    {
        var converter = new FixedColumnConverter(29, OldConversions(ResultShape.Arrow));
        converter.Bind(UnitBatches.Int64(25));

        Assert.False(converter.IsDbNull(0));
        Assert.Equal(decimal.Parse("0.0000000000000000000000000002", CultureInfo.InvariantCulture), converter.Get<decimal>(0));
        ConversionAssert.Fails(() => converter.Get<long>(0), "FIXED", typeof(long));
        Assert.Equal(2.5e-28, converter.Get<double>(0));
        Assert.Equal("0." + new string('0', 27) + "25", converter.Get<string>(0));
        Assert.True(converter.Get<bool>(0));
        Assert.Equal(31L, converter.GetBytes(0, 0, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScaleAboveTwentyEightRoundsTheExtraDigitAndOldArrowReturnsTheArrowDecimal()
    {
        var coefficient = 5 * BigInteger.Pow(10, 28) + 6;
        var text = "0.5" + new string('0', 27) + "6";
        var rounded = decimal.Parse("0.5" + new string('0', 26) + "1", CultureInfo.InvariantCulture);

        var standard = new FixedColumnConverter(29, ConversionOptions.Default);
        standard.Bind(Decimal128Coefficient(29, coefficient));
        Assert.Equal(text, standard.Get<string>(0));
        Assert.Equal(rounded, standard.Get<decimal>(0));
        Assert.Equal(28, DecimalScale(standard.Get<decimal>(0)));

        var json = new FixedColumnConverter(29, OldConversions(ResultShape.Json));
        json.Bind(Decimal128Coefficient(29, coefficient));
        Assert.Equal(text, json.Get<string>(0));
        Assert.Equal(rounded, json.Get<decimal>(0));

        var arrowBatch = Decimal128Coefficient(29, coefficient);
        var arrowValue = Assert.NotNull(arrowBatch.GetValue(0));
        var arrow = new FixedColumnConverter(29, OldConversions(ResultShape.Arrow));
        arrow.Bind(arrowBatch);
        Assert.Equal(arrowValue, arrow.Get<decimal>(0));
        Assert.Equal(DecimalScale(arrowValue), DecimalScale(arrow.Get<decimal>(0)));
        Assert.Equal(arrowValue.ToString(CultureInfo.InvariantCulture), arrow.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TenToTheMinusTwentyEightDoubleReadsTheFullText()
    {
        var converter = new FixedColumnConverter(28, ConversionOptions.Default);
        converter.Bind(UnitBatches.Int64(1));
        Assert.Equal(1E-28, converter.Get<double>(0));

        var arrow = new FixedColumnConverter(28, OldConversions(ResultShape.Arrow));
        arrow.Bind(Decimal128Coefficient(28, 1));
        Assert.Equal((double)decimal.Parse("0." + new string('0', 27) + "1", CultureInfo.InvariantCulture), arrow.Get<double>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullOldArrowCopiesNothingAndOtherNullReadsFail()
    {
        var json = new FixedColumnConverter(0, OldConversions(ResultShape.Json));
        json.Bind(UnitBatches.Int64([null]));
        ConversionAssert.FailsForNull(() => json.Get<char>(0), "FIXED", typeof(char));
        ConversionAssert.FailsForNull(() => json.GetBytes(0, 0, null, 0, 0), "FIXED", typeof(byte[]));
        ConversionAssert.FailsForNull(() => json.Get<long>(0), "FIXED", typeof(long));
        ConversionAssert.FailsForNull(() => json.Get<Guid>(0), "FIXED", typeof(Guid));

        var arrow = new FixedColumnConverter(0, OldConversions(ResultShape.Arrow));
        arrow.Bind(UnitBatches.Int64([null]));
        ConversionAssert.FailsForNull(() => arrow.Get<char>(0), "FIXED", typeof(char));
        Assert.Equal(0L, arrow.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0L, arrow.GetChars(0, 0, null, 0, 0));
        ConversionAssert.FailsForNull(() => arrow.Get<Guid>(0), "FIXED", typeof(Guid));
        Assert.Null(arrow.Get<string>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringReturnsTheDigitsOfAValueOutsideDecimal(string mode)
    {
        var scaleZero = new FixedColumnConverter(0, OverflowAsString(mode));
        scaleZero.Bind(UnitBatches.Int128(ThirtyTwoNines, -ThirtyTwoNines));
        var scaleOne = new FixedColumnConverter(1, OverflowAsString(mode));
        scaleOne.Bind(UnitBatches.Int128AtScale(1, ThirtyTwoNines, -ThirtyTwoNines));

        Assert.Equal("99999999999999999999999999999999", Assert.IsType<string>(scaleZero.GetValue(0)));
        Assert.Equal("-99999999999999999999999999999999", Assert.IsType<string>(scaleZero.GetValue(1)));
        Assert.Equal("99999999999999999999999999999999", Assert.IsType<string>(scaleZero.Get<object>(0)));
        Assert.Equal("9999999999999999999999999999999.9", Assert.IsType<string>(scaleOne.GetValue(0)));
        Assert.Equal("-9999999999999999999999999999999.9", Assert.IsType<string>(scaleOne.GetValue(1)));
        Assert.Equal("-9999999999999999999999999999999.9", Assert.IsType<string>(scaleOne.Get<object>(1)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default, true, false)]
    [InlineData(OldJson, false, true)]
    [InlineData(OldArrow, true, false)]
    public void OverflowAsStringLeavesEveryOtherGetterOfAValueOutsideDecimalUnchanged(string mode, bool booleanValue, bool readsChar)
    {
        var converter = new FixedColumnConverter(0, OverflowAsString(mode));
        converter.Bind(UnitBatches.Int128(ThirtyTwoNines));

        Assert.Equal("99999999999999999999999999999999", converter.Get<string>(0));
        Assert.Equal(1e32, converter.Get<double>(0));
        Assert.Equal(1e32f, converter.Get<float>(0));
        Assert.Equal(booleanValue, converter.Get<bool>(0));
        if (readsChar)
            Assert.Equal('9', converter.Get<char>(0));
        else
            Assert.Null(ConversionAssert.Fails(() => converter.Get<char>(0), "FIXED", typeof(char)).InnerException);

        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<decimal>(0), "FIXED", typeof(decimal)).InnerException);
        Assert.Null(ConversionAssert.Fails(() => converter.Get<long>(0), "FIXED", typeof(long)).InnerException);
        Assert.Null(ConversionAssert.Fails(() => converter.Get<int>(0), "FIXED", typeof(int)).InnerException);
        Assert.Null(ConversionAssert.Fails(() => converter.Get<short>(0), "FIXED", typeof(short)).InnerException);
        Assert.Null(ConversionAssert.Fails(() => converter.Get<byte>(0), "FIXED", typeof(byte)).InnerException);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringKeepsTheTypeOfAnIntegerBatchValue(string mode)
    {
        var converter = new FixedColumnConverter(0, OverflowAsString(mode));
        converter.Bind(UnitBatches.Int64(42, long.MaxValue, long.MinValue));
        var scaled = new FixedColumnConverter(ColumnScale, OverflowAsString(mode));
        scaled.Bind(UnitBatches.Int64(150));

        Assert.Equal(42L, Assert.IsType<long>(converter.GetValue(0)));
        Assert.Equal(long.MaxValue, Assert.IsType<long>(converter.GetValue(1)));
        Assert.Equal(long.MinValue, Assert.IsType<long>(converter.GetValue(2)));
        AssertDecimal(1.5m, mode == OldArrow ? 1 : ColumnScale, scaled.GetValue(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OverflowAsStringReadsAScaleZeroDecimalBatchByMode()
    {
        var beyondLong = (BigInteger)long.MaxValue + 1;
        var belowLong = (BigInteger)long.MinValue - 1;
        var max = (BigInteger)decimal.MaxValue;
        BigInteger[] coefficients = [42, beyondLong, belowLong, max, -max, max + 1, -max - 1];
        var standard = new FixedColumnConverter(0, OverflowAsString(Default));
        standard.Bind(UnitBatches.Int128(coefficients));
        var json = new FixedColumnConverter(0, OverflowAsString(OldJson));
        json.Bind(UnitBatches.Int128(coefficients));
        var arrow = new FixedColumnConverter(0, OverflowAsString(OldArrow));
        arrow.Bind(UnitBatches.Int128(coefficients));

        Assert.Equal(42L, Assert.IsType<long>(standard.GetValue(0)));
        AssertDecimal(9223372036854775808m, 0, standard.GetValue(1));
        AssertDecimal(-9223372036854775809m, 0, standard.GetValue(2));
        AssertDecimal(decimal.MaxValue, 0, standard.GetValue(3));
        AssertDecimal(decimal.MinValue, 0, standard.GetValue(4));

        Assert.Equal(42L, Assert.IsType<long>(json.GetValue(0)));
        Assert.Equal("9223372036854775808", Assert.IsType<string>(json.GetValue(1)));
        Assert.Equal("-9223372036854775809", Assert.IsType<string>(json.GetValue(2)));
        Assert.Equal("79228162514264337593543950335", Assert.IsType<string>(json.GetValue(3)));
        Assert.Equal("-79228162514264337593543950335", Assert.IsType<string>(json.GetValue(4)));
        Assert.Equal(decimal.MaxValue, json.Get<decimal>(3));
        Assert.Equal(decimal.MinValue, json.Get<decimal>(4));

        AssertDecimal(42m, 0, arrow.GetValue(0));
        AssertDecimal(9223372036854775808m, 0, arrow.GetValue(1));
        AssertDecimal(-9223372036854775809m, 0, arrow.GetValue(2));
        AssertDecimal(decimal.MaxValue, 0, arrow.GetValue(3));
        AssertDecimal(decimal.MinValue, 0, arrow.GetValue(4));

        foreach (var converter in new[] { standard, json, arrow })
        {
            Assert.Equal("79228162514264337593543950336", Assert.IsType<string>(converter.GetValue(5)));
            Assert.Equal("-79228162514264337593543950336", Assert.IsType<string>(converter.GetValue(6)));
            Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<decimal>(5), "FIXED", typeof(decimal)).InnerException);
            Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<decimal>(6), "FIXED", typeof(decimal)).InnerException);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringReturnsTheNearestDecimalAtTheEdgeOfTheDecimalRangeForAScaledValue(string mode)
    {
        var max = (BigInteger)decimal.MaxValue;
        var converter = new FixedColumnConverter(1, OverflowAsString(mode));
        converter.Bind(UnitBatches.Int128AtScale(1, max * 10, -max * 10, max, (max * 10) + 4, (max * 10) + 5, (max + 1) * 10, -(max + 1) * 10));

        AssertDecimal(decimal.MaxValue, 0, converter.GetValue(0));
        AssertDecimal(decimal.MinValue, 0, converter.GetValue(1));
        AssertDecimal(7922816251426433759354395033.5m, 1, converter.GetValue(2));
        AssertDecimal(decimal.MaxValue, 0, converter.GetValue(3));
        Assert.Equal("79228162514264337593543950335.5", Assert.IsType<string>(converter.GetValue(4)));
        Assert.Equal("79228162514264337593543950336.0", Assert.IsType<string>(converter.GetValue(5)));
        Assert.Equal("-79228162514264337593543950336.0", Assert.IsType<string>(converter.GetValue(6)));
        Assert.Equal(decimal.MaxValue, converter.Get<decimal>(0));
        Assert.Equal(decimal.MinValue, converter.Get<decimal>(1));
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<decimal>(4), "FIXED", typeof(decimal)).InnerException);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringKeepsAValueAboveScaleTwentyEightADecimal(string mode)
    {
        var scaleThirtyBatch = UnitBatches.Int128AtScale(30, BigInteger.Pow(10, 30), -((5 * BigInteger.Pow(10, 29)) + 60));
        var scaleThirty = new FixedColumnConverter(30, OverflowAsString(mode));
        scaleThirty.Bind(scaleThirtyBatch);
        var scaleThirtySevenBatch = UnitBatches.Int128AtScale(37, BigInteger.Pow(10, 37), -(BigInteger.Pow(10, 38) - 1));
        var scaleThirtySeven = new FixedColumnConverter(37, OverflowAsString(mode));
        scaleThirtySeven.Bind(scaleThirtySevenBatch);
        var integerBatch = new FixedColumnConverter(37, OverflowAsString(mode));
        integerBatch.Bind(UnitBatches.Int64(1_000_000));
        decimal Expected(Decimal128Array batch, int row, decimal nearest) =>
            mode == OldArrow ? batch.GetValue(row)!.Value : nearest;

        var negativeHalf = Expected(scaleThirtyBatch, 1, -0.5000000000000000000000000001m);
        var almostMinusTen = Expected(scaleThirtySevenBatch, 1, -10.000000000000000000000000000m);
        AssertDecimal(Expected(scaleThirtyBatch, 0, 1.0000000000000000000000000000m), scaleThirty.GetValue(0));
        AssertDecimal(negativeHalf, scaleThirty.GetValue(1));
        AssertDecimal(Expected(scaleThirtySevenBatch, 0, 1.0000000000000000000000000000m), scaleThirtySeven.GetValue(0));
        AssertDecimal(almostMinusTen, scaleThirtySeven.GetValue(1));
        AssertDecimal(0.0000000000000000000000000000m, integerBatch.GetValue(0));
        Assert.Equal(negativeHalf, scaleThirty.Get<decimal>(1));
        Assert.Equal(almostMinusTen, scaleThirtySeven.Get<decimal>(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringReadsNullAsDbNull(string mode)
    {
        var integer = new FixedColumnConverter(0, OverflowAsString(mode));
        integer.Bind(UnitBatches.Int64([null]));
        var wide = new FixedColumnConverter(30, OverflowAsString(mode));
        wide.Bind(new Decimal128Array.Builder(new Apache.Arrow.Types.Decimal128Type(38, 30)).AppendNull().Build());

        foreach (var converter in new[] { integer, wide })
        {
            Assert.True(converter.IsNull(0));
            Assert.True(converter.IsDbNull(0));
            Assert.Same(DBNull.Value, converter.GetValue(0));
            Assert.Same(DBNull.Value, converter.Get<object>(0));
            Assert.Null(converter.Get<string>(0));
            ConversionAssert.FailsForNull(() => converter.Get<long>(0), "FIXED", typeof(long));
            ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "FIXED", typeof(decimal));
            ConversionAssert.FailsForNull(() => converter.Get<double>(0), "FIXED", typeof(double));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void OverflowAsStringFollowsThePhysicalTypeOfEachBatch(string mode)
    {
        var beyondLong = (BigInteger)long.MaxValue + 1;
        var converter = new FixedColumnConverter(0, OverflowAsString(mode));

        converter.Bind(new Int8Array.Builder().Append(42).Build());
        Assert.Equal(42L, Assert.IsType<long>(converter.GetValue(0)));
        converter.Bind(new Int16Array.Builder().Append(300).Build());
        Assert.Equal(300L, Assert.IsType<long>(converter.GetValue(0)));
        converter.Bind(new Int32Array.Builder().Append(70_000).Build());
        Assert.Equal(70_000L, Assert.IsType<long>(converter.GetValue(0)));
        converter.Bind(UnitBatches.Int64(long.MaxValue));
        Assert.Equal(long.MaxValue, Assert.IsType<long>(converter.GetValue(0)));

        converter.Bind(UnitBatches.Int128(42, ThirtyTwoNines, beyondLong));
        if (mode == OldArrow)
            AssertDecimal(42m, 0, converter.GetValue(0));
        else
            Assert.Equal(42L, Assert.IsType<long>(converter.GetValue(0)));
        Assert.Equal("99999999999999999999999999999999", Assert.IsType<string>(converter.GetValue(1)));
        if (mode == OldJson)
            Assert.Equal("9223372036854775808", Assert.IsType<string>(converter.GetValue(2)));
        else
            AssertDecimal(9223372036854775808m, 0, converter.GetValue(2));

        converter.Bind(new Int8Array.Builder().Append(-7).Build());
        Assert.Equal(-7L, Assert.IsType<long>(converter.GetValue(0)));
        Assert.Equal("-7", converter.Get<string>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(Default)]
    [InlineData(OldJson)]
    [InlineData(OldArrow)]
    public void WithoutOverflowAsStringAValueOutsideDecimalIsAConversionError(string mode)
    {
        var converter = new FixedColumnConverter(0, OverflowAsString(mode) with { NumberOverflowAsString = false });
        converter.Bind(UnitBatches.Int128(ThirtyTwoNines));
        var scaled = new FixedColumnConverter(1, OverflowAsString(mode) with { NumberOverflowAsString = false });
        scaled.Bind(UnitBatches.Int128AtScale(1, ThirtyTwoNines));

        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.GetValue(0), "FIXED", typeof(object)).InnerException);
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => converter.Get<object>(0), "FIXED", typeof(object)).InnerException);
        Assert.Equal("99999999999999999999999999999999", converter.Get<string>(0));
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => scaled.GetValue(0), "FIXED", typeof(object)).InnerException);
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => scaled.Get<decimal>(0), "FIXED", typeof(decimal)).InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalGettersReturnTheNearestDecimalForAScaledCoefficientWiderThanNinetySixBits()
    {
        var max = (BigInteger)decimal.MaxValue;
        var standard = new FixedColumnConverter(1, ConversionOptions.Default);
        standard.Bind(UnitBatches.Int128AtScale(1, max * 10, (max * 10) + 4, (max * 10) + 5));
        var json = new FixedColumnConverter(2, OldConversions(ResultShape.Json));
        json.Bind(UnitBatches.Int128AtScale(2, BigInteger.Parse("792281625142643375935439503355", CultureInfo.InvariantCulture)));

        Assert.Equal(decimal.MaxValue, standard.Get<decimal>(0));
        Assert.Equal(0, DecimalScale(standard.Get<decimal>(0)));
        AssertDecimal(decimal.MaxValue, 0, standard.GetValue(1));
        Assert.IsType<OverflowException>(ConversionAssert.Fails(() => standard.Get<decimal>(2), "FIXED", typeof(decimal)).InnerException);
        AssertDecimal(7922816251426433759354395034m, 0, json.GetValue(0));
    }

    private static ConversionOptions OverflowAsString(string mode)
    {
        var options = mode switch
        {
            Default => ConversionOptions.Default,
            OldJson => OldConversions(ResultShape.Json),
            OldArrow => OldConversions(ResultShape.Arrow),
            _ => throw new ArgumentOutOfRangeException(nameof(mode), mode, null),
        };
        return options with { NumberOverflowAsString = true };
    }

    private static void AssertDecimal(decimal expected, object? actual) =>
        AssertDecimal(expected, DecimalScale(expected), actual);

    private static void AssertDecimal(decimal expected, int scale, object? actual)
    {
        var value = Assert.IsType<decimal>(actual);
        Assert.Equal(expected, value);
        Assert.Equal(scale, DecimalScale(value));
    }

    private static ConversionOptions OldConversions(ResultShape shape) => new(true, shape);

    private static void AssertNullRow(FixedColumnConverter converter)
    {
        Assert.True(converter.IsNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Null(converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => converter.Get<long>(0), "FIXED", typeof(long));
        ConversionAssert.FailsForNull(() => converter.Get<int>(0), "FIXED", typeof(int));
        ConversionAssert.FailsForNull(() => converter.Get<short>(0), "FIXED", typeof(short));
        ConversionAssert.FailsForNull(() => converter.Get<byte>(0), "FIXED", typeof(byte));
        ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), "FIXED", typeof(decimal));
        ConversionAssert.FailsForNull(() => converter.Get<double>(0), "FIXED", typeof(double));
        ConversionAssert.FailsForNull(() => converter.Get<float>(0), "FIXED", typeof(float));
        ConversionAssert.FailsForNull(() => converter.Get<bool>(0), "FIXED", typeof(bool));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), "FIXED", typeof(char));
        ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), "FIXED", typeof(byte[]));
        ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), "FIXED", typeof(char[]));
        ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), "FIXED", typeof(Guid));
        ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), "FIXED", typeof(DateTime));
        ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), "FIXED", typeof(TimeSpan));
    }

    private static void AssertNotSupportedForAValue(Func<object?> read, Type target) =>
        Assert.Equal("[value hidden]", ConversionAssert.Fails(read, "FIXED", target).Args[0]);

    private static T? Read<T>(string arrowType, int scale, long coefficient)
    {
        var converter = new FixedColumnConverter(scale, ConversionOptions.Default);
        converter.Bind(Coefficient(arrowType, coefficient));
        return converter.Get<T>(0);
    }

    private static int DecimalScale(decimal value) => (decimal.GetBits(value)[3] >> 16) & 0xFF;

    private static Decimal128Array Decimal128Coefficient(int scale, BigInteger coefficient)
    {
        var bytes = new byte[16];
        var raw = coefficient.ToByteArray();
        var sign = coefficient.Sign < 0 ? (byte)0xFF : (byte)0x00;
        for (var b = 0; b < 16; b++)
            bytes[b] = b < raw.Length ? raw[b] : sign;

        var data = new ArrayData(
            new Apache.Arrow.Types.Decimal128Type(38, scale),
            1,
            0,
            0,
            [ArrowBuffer.Empty, new ArrowBuffer(bytes)]);
        return new Decimal128Array(data);
    }

    private static Decimal128Array Decimal128AtScale(decimal value)
    {
        var scale = (byte)DecimalScale(value);
        var builder = new Decimal128Array.Builder(new Apache.Arrow.Types.Decimal128Type(38, scale));
        builder.Append(value);
        return builder.Build();
    }

    private static IArrowArray Coefficient(string arrowType, long value) => arrowType switch
    {
        "Int8" => new Int8Array.Builder().Append((sbyte)value).Build(),
        "Int16" => new Int16Array.Builder().Append((short)value).Build(),
        "Int32" => new Int32Array.Builder().Append((int)value).Build(),
        "Int64" => UnitBatches.Int64(value),
        "Decimal128" => UnitBatches.Int128(value),
        _ => throw new ArgumentOutOfRangeException(nameof(arrowType), arrowType, null),
    };

    private static IArrowArray NullBatch(string arrowType) => arrowType switch
    {
        "Int8" => new Int8Array.Builder().AppendNull().Build(),
        "Int16" => new Int16Array.Builder().AppendNull().Build(),
        "Int32" => new Int32Array.Builder().AppendNull().Build(),
        "Int64" => UnitBatches.Int64([null]),
        "Decimal128" => new Decimal128Array.Builder(new Apache.Arrow.Types.Decimal128Type(38, 0)).AppendNull().Build(),
        _ => throw new ArgumentOutOfRangeException(nameof(arrowType), arrowType, null),
    };

    private static IArrowArray MinusFortyTwo(string arrowType) => arrowType switch
    {
        "Int8" => new Int8Array.Builder().Append(-42).Build(),
        "Int16" => new Int16Array.Builder().Append(-42).Build(),
        "Int32" => new Int32Array.Builder().Append(-42).Build(),
        "Int64" => UnitBatches.Int64(-42),
        "Decimal128" => UnitBatches.Decimals(-42m),
        _ => throw new ArgumentOutOfRangeException(nameof(arrowType), arrowType, null),
    };
}
