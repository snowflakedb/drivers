using System.Globalization;
using System.Text;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class VectorColumnConverterTest
{
    private const string HiddenValue = "[value hidden]";

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void ValueIsTheTextOfTheElements(bool old, bool arrow)
    {
        InCulture(CultureInfo.InvariantCulture, () =>
        {
            var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
            converter.Bind(UnitBatches.IntVectors(3, [1, 2, 3], [-2147483648, 0, 2147483647]));

            Assert.Equal(typeof(string), converter.FieldType);
            Assert.Equal("VECTOR", converter.SnowflakeType);
            Assert.Equal(new ConversionOptions(old, Shape(arrow)), converter.Options);
            Assert.Equal("[1,2,3]", Assert.IsType<string>(converter.GetValue(0)));
            Assert.Equal("[1,2,3]", Assert.IsType<string>(converter.Get<object>(0)));
            Assert.Equal("[1,2,3]", converter.Get<string>(0));
            Assert.Equal("[-2147483648,0,2147483647]", converter.Get<string>(1));
            Assert.False(converter.IsNull(0));
            Assert.False(converter.IsDbNull(0));
            AssertCopies(converter, 0, "[1,2,3]");
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public void FloatTextHasSixDecimalsRoundedHalfToEven(bool old, bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-string-six-decimals", "pins the new driver's behavior");

        var converter = BindFloats(old, Shape(arrow), 3,
            [1.5f, 2.25f, -3.125f],
            [0.1f, 1e10f, 1e-10f],
            [1e30f, -1e-30f, 0f],
            [100000000f, 0.5f, 123456789.123f],
            [0.0078125f, 0.0234375f, -0f],
            [float.MaxValue, float.Epsilon, 16777216f],
            [0.0000005f, 0.0000015f, 0.0000025f],
            [float.NaN, float.PositiveInfinity, float.NegativeInfinity]);

        Assert.Equal("[1.500000,2.250000,-3.125000]", converter.Get<string>(0));
        Assert.Equal("[0.100000,10000000000.000000,0.000000]", converter.Get<string>(1));
        Assert.Equal("[1000000015047466219876688855040.000000,-0.000000,0.000000]", converter.Get<string>(2));
        Assert.Equal("[100000000.000000,0.500000,123456792.000000]", converter.Get<string>(3));
        Assert.Equal("[0.007812,0.023438,-0.000000]", converter.Get<string>(4));
        Assert.Equal("[340282346638528859811704183484516925440.000000,0.000000,16777216.000000]", converter.Get<string>(5));
        Assert.Equal("[0.000000,0.000002,0.000002]", converter.Get<string>(6));
        Assert.Equal("[NaN,Infinity,-Infinity]", converter.Get<string>(7));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public void TextIsCultureInvariant(bool old, bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-string-six-decimals", "pins the new driver's behavior");
        InCulture(TestCultures.UnicodeMinus(), () =>
        {
            var ints = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
            ints.Bind(UnitBatches.IntVectors(3, [300, -5, 40000]));
            var floats = BindFloats(old, Shape(arrow), 3, [1000.5f, -3.125f, 0.1f]);

            Assert.Equal("[300,-5,40000]", ints.Get<string>(0));
            Assert.Equal("[1000.500000,-3.125000,0.100000]", floats.Get<string>(0));
        });
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var floats = BindFloats(old, Shape(arrow), 3, [1000.5f, -3.125f, 0.1f]);

            Assert.Equal("[1000.500000,-3.125000,0.100000]", floats.Get<string>(0));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextWritesEachElementInTheCurrentCulture()
    {
        InCulture(CultureInfo.GetCultureInfo("en-US"), () =>
        {
            var floats = BindFloats(old: true, ResultShape.Arrow, 3,
                [1.5f, 2.25f, -3.125f],
                [0.1f, 1e10f, 1e-10f],
                [1e30f, -1e-30f, 0f],
                [1000.5f, 1.1234568f, 0.5f]);
            var ints = new VectorColumnConverter(new ConversionOptions(true, ResultShape.Arrow));
            ints.Bind(UnitBatches.IntVectors(3, [300, -5, 40000]));

            Assert.Equal("[1.500000,2.250000,-3.125000]", floats.Get<string>(0));
            Assert.Equal("[0.100000,1E+10,1E-10]", floats.Get<string>(1));
            Assert.Equal("[1E+30,-1E-30,0.000000]", floats.Get<string>(2));
            Assert.Equal("[1,000.500000,1.123457,0.500000]", floats.Get<string>(3));
            Assert.Equal("[300,-5,40000]", ints.Get<string>(0));
        });
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var floats = BindFloats(old: true, ResultShape.Arrow, 3, [1.5f, 2.25f, -3.125f], [1000.5f, 0.1f, 1e10f]);

            Assert.Equal("[1,500000,2,250000,-3,125000]", floats.Get<string>(0));
            Assert.Equal("[1\u00A0000,500000,0,100000,1E+10]", floats.Get<string>(1));
        });
        InCulture(TestCultures.UnicodeMinus(), () =>
        {
            var floats = BindFloats(old: true, ResultShape.Arrow, 1, [-3.125f]);
            var ints = new VectorColumnConverter(new ConversionOptions(true, ResultShape.Arrow));
            ints.Bind(UnitBatches.IntVectors(1, [-5]));

            Assert.Equal("[\u22123.125000]", floats.Get<string>(0));
            Assert.Equal("[\u22125]", ints.Get<string>(0));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowBytesAreAscii()
    {
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var converter = BindFloats(old: true, ResultShape.Arrow, 1, [1000.5f]);
            var buffer = new byte[14];

            Assert.Equal(14L, converter.GetBytes(0, 0, buffer, 0, buffer.Length));
            Assert.Equal(Encoding.ASCII.GetBytes("[1?000,500000]"), buffer);
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void IntVectorReadsAsIntAndLongArrays(bool old, bool arrow)
    {
        var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(UnitBatches.IntVectors(3, [-2147483648, 0, 2147483647]));

        Assert.Equal(new[] { -2147483648, 0, 2147483647 }, converter.Get<int[]>(0));
        Assert.Equal(new[] { -2147483648L, 0L, 2147483647L }, converter.Get<long[]>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorReadsTheValueOfTheSixDecimalTextUnlessItHasAnExponent(bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-array-arrow-text-parse", "pins the new driver's behavior");

        var converter = BindFloats(
            old: false,
            Shape(arrow),
            4,
            [0.0078125f, 1.1234568f, 1e-10f, -1e-30f],
            [1000.5f, 0.1f, -3.125f, 1e10f],
            [0.001f, 0.0009999999f, -0.0005f, 0.00005f]);

        Assert.Equal(new[] { 0.007812d, 1.123457d, 1e-10d, -1e-30d }, converter.Get<double[]>(0));
        Assert.Equal(new[] { 1000.5d, 0.1d, -3.125d, 1e10d }, converter.Get<double[]>(1));
        Assert.Equal(new[] { 0.001d, 0.001d, -0.0005d, 5e-05d }, converter.Get<double[]>(2));
        Assert.Equal(new[] { 0.007812f, 1.123457f, 1e-10f, -1e-30f }, converter.Get<float[]>(0));
        Assert.Equal(new[] { 1000.5f, 0.1f, -3.125f, 1e10f }, converter.Get<float[]>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonFloatVectorReadsTheValueOfTheSixDecimalText()
    {
        var converter = BindFloats(old: true, ResultShape.Json, 4, [0.0078125f, 1.1234568f, 1e-10f, -1e-30f], [1e30f, 123456789.123f, 1000.5f, -3.125f]);

        Assert.Equal(new[] { 0.007812d, 1.123457d, 0d, 0d }, converter.Get<double[]>(0));
        Assert.Equal(new[] { 1.0000000150474662E+30d, 123456792d, 1000.5d, -3.125d }, converter.Get<double[]>(1));
        Assert.Equal(new[] { 0.007812f, 1.123457f, 0f, 0f }, converter.Get<float[]>(0));
        Assert.Equal(new[] { 1e30f, 123456792f, 1000.5f, -3.125f }, converter.Get<float[]>(1));
        Assert.Equal(0L, BitConverter.DoubleToInt64Bits(Assert.IsType<double[]>(converter.Get<double[]>(0))[3]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowFloatVectorReadsTheValueOfTheInvariantText()
    {
        Skip.OnOldDriver("BD#vector-get-array-arrow-text-parse", "pins the new driver's behavior");
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var converter = BindFloats(old: true, ResultShape.Arrow, 4, [1.1234568f, 1e-10f, 1000.5f, -1e-30f], [1.5f, 2.25f, -3.125f, 0f]);

            Assert.Equal(new[] { 1.123457d, 1e-10d, 1000.5d, -1e-30d }, converter.Get<double[]>(0));
            Assert.Equal(new[] { 1.5d, 2.25d, -3.125d, 0d }, converter.Get<double[]>(1));
            Assert.Equal(new[] { 1.123457f, 1e-10f, 1000.5f, -1e-30f }, converter.Get<float[]>(0));
            Assert.Equal(new[] { 1.5f, 2.25f, -3.125f, 0f }, converter.Get<float[]>(1));
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void NaNAndTheInfinitiesReadAsFloatAndDoubleArrays(bool old, bool arrow)
    {
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var converter = BindFloats(old, Shape(arrow), 3, [float.NaN, float.PositiveInfinity, float.NegativeInfinity]);

            Assert.Equal(new[] { float.NaN, float.PositiveInfinity, float.NegativeInfinity }, converter.Get<float[]>(0));
            Assert.Equal(new float?[] { float.NaN, float.PositiveInfinity, float.NegativeInfinity }, converter.Get<float?[]>(0));
            Assert.Equal(new[] { double.NaN, double.PositiveInfinity, double.NegativeInfinity }, converter.Get<double[]>(0));
            Assert.Equal(new double?[] { double.NaN, double.PositiveInfinity, double.NegativeInfinity }, converter.Get<double?[]>(0));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowFloatVectorReadsTheRangeEdgesFromTheirText()
    {
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var converter = BindFloats(old: true, ResultShape.Arrow, 4, [float.MaxValue, float.MinValue, float.Epsilon, -0f]);

            var doubles = Assert.IsType<double[]>(converter.Get<double[]>(0));
            var floats = Assert.IsType<float[]>(converter.Get<float[]>(0));
            if (RuntimeNumbers.SingleTextIsShortest)
            {
                Assert.Equal(new[] { 3.4028235E+38d, -3.4028235E+38d, 1E-45d, 0d }, doubles);
                Assert.Equal(new[] { float.MaxValue, float.MinValue, float.Epsilon, 0f }, floats);
            }
            else
            {
                Assert.Equal(new[] { 3.402823E+38d, -3.402823E+38d, 1.401298E-45d, 0d }, doubles);
                Assert.Equal(new[] { 3.402823E+38f, -3.402823E+38f, float.Epsilon, 0f }, floats);
            }

            Assert.Equal(0L, BitConverter.DoubleToInt64Bits(doubles[3]));
            Assert.Equal(0L, BitConverter.DoubleToInt64Bits(floats[3]));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowTextWritesNaNTheInfinitiesAndTheRangeEdgesInTheCurrentCulture()
    {
        InCulture(CultureInfo.GetCultureInfo("en-US"), () =>
        {
            var numbers = CultureInfo.CurrentCulture.NumberFormat;
            var converter = BindFloats(old: true, ResultShape.Arrow, 3,
                [float.NaN, float.PositiveInfinity, float.NegativeInfinity],
                [float.MaxValue, float.MinValue, float.Epsilon]);

            Assert.Equal($"[{numbers.NaNSymbol},{numbers.PositiveInfinitySymbol},{numbers.NegativeInfinitySymbol}]", converter.Get<string>(0));
            Assert.Equal(
                RuntimeNumbers.SingleTextIsShortest ? "[3.4028235E+38,-3.4028235E+38,1E-45]" : "[3.402823E+38,-3.402823E+38,1.401298E-45]",
                converter.Get<string>(1));
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorReadsTheSameElementsUnderEveryCulture(bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-array-arrow-text-parse", "pins the new driver's behavior");
        foreach (var culture in new[] { CultureInfo.GetCultureInfo("en-US"), CultureInfo.GetCultureInfo("pl-PL"), TestCultures.UnicodeMinus() })
        {
            InCulture(culture, () =>
            {
                var converter = BindFloats(old: false, Shape(arrow), 3, [1000.5f, -3.125f, 1.5f]);

                Assert.Equal(new[] { 1000.5d, -3.125d, 1.5d }, converter.Get<double[]>(0));
                Assert.Equal(new[] { 1000.5f, -3.125f, 1.5f }, converter.Get<float[]>(0));
            });
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void IntVectorAsANonIntegerArrayTypeIsAStructuredTypeReadError(bool old, bool arrow)
    {
        var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(UnitBatches.IntVectors(3, [1, 2, 3]));

        AssertIntVectorRejectsNonIntegerElementTypes(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void IntVectorReadsEveryIntegerTypeThatHoldsEachElement(bool old, bool arrow)
    {
        var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(UnitBatches.IntVectors(
            2,
            [-32768, 32767],
            [0, 65535],
            [0, 255],
            [-128, 127],
            [-32769, 0],
            [32768, 0],
            [-1, 0],
            [65536, 0],
            [256, 0],
            [-129, 0],
            [128, 0],
            [-2147483648, 2147483647]));

        Assert.Equal(new short[] { -32768, 32767 }, converter.Get<short[]>(0));
        Assert.Equal(new short?[] { -32768, 32767 }, converter.Get<short?[]>(0));
        Assert.Equal(new ushort[] { 0, 65535 }, converter.Get<ushort[]>(1));
        Assert.Equal(new ushort?[] { 0, 65535 }, converter.Get<ushort?[]>(1));
        Assert.Equal(new byte[] { 0, 255 }, converter.Get<byte[]>(2));
        Assert.Equal(new byte?[] { 0, 255 }, converter.Get<byte?[]>(2));
        Assert.Equal(new sbyte[] { -128, 127 }, converter.Get<sbyte[]>(3));
        Assert.Equal(new sbyte?[] { -128, 127 }, converter.Get<sbyte?[]>(3));
        Assert.Equal(new int?[] { -2147483648, 2147483647 }, converter.Get<int?[]>(11));
        Assert.Equal(new long?[] { -2147483648L, 2147483647L }, converter.Get<long?[]>(11));

        AssertElementReadFails(() => converter.Get<short[]>(4), 0);
        AssertElementReadFails(() => converter.Get<short[]>(5), 0);
        AssertElementReadFails(() => converter.Get<short?[]>(5), 0);
        AssertElementReadFails(() => converter.Get<ushort[]>(6), 0);
        AssertElementReadFails(() => converter.Get<ushort[]>(7), 0);
        AssertElementReadFails(() => converter.Get<ushort?[]>(7), 0);
        AssertElementReadFails(() => converter.Get<byte[]>(6), 0);
        AssertElementReadFails(() => converter.Get<byte[]>(8), 0);
        AssertElementReadFails(() => converter.Get<byte?[]>(8), 0);
        AssertElementReadFails(() => converter.Get<sbyte[]>(9), 0);
        AssertElementReadFails(() => converter.Get<sbyte[]>(10), 0);
        AssertElementReadFails(() => converter.Get<sbyte?[]>(10), 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorReadsDecimalAndObjectFromTheSixDecimalText(bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-array-element-types", "pins the new driver's behavior");

        var converter = BindFloats(
            old: false,
            Shape(arrow),
            3,
            [1.5f, 2.25f, -3.125f],
            [0.1f, 1e10f, 1e-10f],
            [1e30f, -1e-30f, 0f],
            [123456789.123f, 1000.5f, 0.0078125f],
            [0.00005f, 0.0001f, 0f],
            [1f, float.NaN, 3f]);

        var decimals = Assert.IsType<decimal[]>(converter.Get<decimal[]>(0));
        Assert.Equal(new[] { "1.5", "2.25", "-3.125" }, decimals.Select(static value => value.ToString(CultureInfo.InvariantCulture)).ToArray());
        Assert.Equal(new decimal?[] { 1.5m, 2.25m, -3.125m }, converter.Get<decimal?[]>(0));
        Assert.Equal(new decimal[] { 0.1m, 10000000000m, 0.0000000001m }, converter.Get<decimal[]>(1));
        Assert.Equal(new decimal[] { 123456792m, 1000.5m, 0.007812m }, converter.Get<decimal[]>(3));
        Assert.Equal(new decimal[] { 0.00005m, 0.0001m, 0m }, converter.Get<decimal[]>(4));
        AssertElementReadFails(() => converter.Get<decimal[]>(2), 0);
        AssertElementReadFails(() => converter.Get<decimal?[]>(2), 0);
        AssertElementReadFails(() => converter.Get<decimal[]>(5), 1);

        Assert.Equal(new object[] { 1.5m, 2.25m, -3.125m }, converter.Get<object[]>(0));
        Assert.Equal(new object[] { 0.1m, 10000000000m, 1E-10d }, converter.Get<object[]>(1));
        Assert.Equal(new object[] { 1.0000000150474662E+30d, -1E-30d, 0m }, converter.Get<object[]>(2));
        Assert.Equal(new object[] { 5E-05d, 0.0001m, 0m }, converter.Get<object[]>(4));
        AssertElementReadFails(() => converter.Get<object[]>(5), 1);
        AssertFloatVectorRejectsIntegerAndStringElementTypes(converter, old: false);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void AnIntegerTypeFailsAtTheFirstElementThatDoesNotFitIt(bool old, bool arrow)
    {
        var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(UnitBatches.IntVectors(3, [15, 2, -7], [1, 2, 40000]));

        AssertElementReadFails(() => converter.Get<byte[]>(0), 2);
        AssertElementReadFails(() => converter.Get<ushort?[]>(0), 2);
        AssertElementReadFails(() => converter.Get<short[]>(1), 2);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorAsAnIntegerTypeFailsAtTheFirstElementThatDoesNotFitIt(bool arrow)
    {
        var converter = BindFloats(old: false, Shape(arrow), 3, [1f, 2.5f, 3f], [1f, 2f, 3000000000f]);

        AssertElementReadFails(() => converter.Get<int[]>(0), 1);
        AssertElementReadFails(() => converter.Get<long?[]>(0), 1);
        AssertElementReadFails(() => converter.Get<int[]>(1), 2);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorReadsWholeNumbersAsEveryIntegerTypeThatHoldsThem(bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-array-element-types", "pins the new driver's behavior");

        var converter = BindFloats(
            old: false,
            Shape(arrow),
            3,
            [15f, 2f, -7f],
            [40000f, 1f, -0f],
            [3000000000f, 4f, 0f],
            [255f, 0f, 1f],
            [-128f, 127f, 0f],
            [-9223372036854775808f, 0f, 1f]);

        Assert.Equal(new[] { 15, 2, -7 }, converter.Get<int[]>(0));
        Assert.Equal(new[] { 15L, 2L, -7L }, converter.Get<long[]>(0));
        Assert.Equal(new short[] { 15, 2, -7 }, converter.Get<short[]>(0));
        Assert.Equal(new sbyte[] { 15, 2, -7 }, converter.Get<sbyte[]>(0));
        Assert.Equal(new int?[] { 15, 2, -7 }, converter.Get<int?[]>(0));
        Assert.Equal(new long?[] { 15, 2, -7 }, converter.Get<long?[]>(0));
        Assert.Equal(new short?[] { 15, 2, -7 }, converter.Get<short?[]>(0));
        Assert.Equal(new sbyte?[] { 15, 2, -7 }, converter.Get<sbyte?[]>(0));
        AssertElementReadFails(() => converter.Get<byte[]>(0), 2);
        AssertElementReadFails(() => converter.Get<ushort[]>(0), 2);
        AssertElementReadFails(() => converter.Get<ushort?[]>(0), 2);

        Assert.Equal(new[] { 40000, 1, 0 }, converter.Get<int[]>(1));
        Assert.Equal(new ushort[] { 40000, 1, 0 }, converter.Get<ushort[]>(1));
        AssertElementReadFails(() => converter.Get<short[]>(1), 0);
        AssertElementReadFails(() => converter.Get<byte[]>(1), 0);

        Assert.Equal(new[] { 3000000000L, 4L, 0L }, converter.Get<long[]>(2));
        AssertElementReadFails(() => converter.Get<int[]>(2), 0);
        AssertElementReadFails(() => converter.Get<int?[]>(2), 0);

        Assert.Equal(new byte[] { 255, 0, 1 }, converter.Get<byte[]>(3));
        Assert.Equal(new byte?[] { 255, 0, 1 }, converter.Get<byte?[]>(3));
        Assert.Equal(new sbyte[] { -128, 127, 0 }, converter.Get<sbyte[]>(4));
        Assert.Equal(new long[] { long.MinValue, 0, 1 }, converter.Get<long[]>(5));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorAsAnIntegerTypeFailsForAnElementThatIsNotAWholeNumberInsideIt(bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-array-element-types", "pins the new driver's behavior");

        var converter = BindFloats(
            old: false,
            Shape(arrow),
            3,
            [1.5f, 2f, 3f],
            [1f, 2f, 0.1f],
            [1f, float.NaN, 3f],
            [1f, float.PositiveInfinity, 3f],
            [1f, float.NegativeInfinity, 3f],
            [9223372036854775808f, 0f, 0f],
            [1e19f, 0f, 0f],
            [-1e19f, 0f, 0f]);

        var failingIndexes = new[] { 0, 2, 1, 1, 1, 0, 0, 0 };
        for (var row = 0; row < failingIndexes.Length; row++)
        {
            var current = row;
            var index = failingIndexes[row];
            AssertElementReadFails(() => converter.Get<long[]>(current), index);
            AssertElementReadFails(() => converter.Get<int[]>(current), index);
            AssertElementReadFails(() => converter.Get<long?[]>(current), index);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void DefaultFloatVectorReadsNullableFloatsFromTheSixDecimalText(bool arrow)
    {
        var converter = BindFloats(old: false, Shape(arrow), 3, [0.1f, 1e30f, -0f]);

        Assert.Equal(new float?[] { 0.1f, 1e30f, 0f }, converter.Get<float?[]>(0));
        Assert.Equal(new double?[] { 0.1d, 1.0000000150474662E+30d, 0d }, converter.Get<double?[]>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldFloatVectorAsAnIntegerOrStringArrayTypeIsAStructuredTypeReadError(bool arrow)
    {
        var converter = BindFloats(old: true, Shape(arrow), 3, [1.5f, 2.25f, -3.125f], [15f, 2f, -7f]);

        AssertFloatVectorRejectsIntegerAndStringElementTypes(converter, old: true);
        AssertArrayReadFails(() => converter.Get<int[]>(1));
        AssertArrayReadFails(() => converter.Get<long[]>(1));
        AssertArrayReadFails(() => converter.Get<short[]>(1));
        AssertArrayReadFails(() => converter.Get<int?[]>(1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonFloatVectorReadsDecimalObjectAndNullableFloatsFromTheSixDecimalText()
    {
        var converter = BindFloats(old: true, ResultShape.Json, 3,
            [1.5f, 2.25f, -3.125f],
            [0.1f, 1e10f, 1e-10f],
            [1e30f, -1e-30f, 0f],
            [123456789.123f, 1000.5f, 0.0078125f],
            [0.00005f, 0.0001f, 0f]);

        var decimals = Assert.IsType<decimal[]>(converter.Get<decimal[]>(0));
        Assert.Equal(new[] { "1.5", "2.25", "-3.125" }, decimals.Select(static value => value.ToString(CultureInfo.InvariantCulture)).ToArray());
        Assert.Equal(new decimal?[] { 1.5m, 2.25m, -3.125m }, converter.Get<decimal?[]>(0));
        Assert.Equal(new decimal[] { 0.1m, 10000000000m, 0m }, converter.Get<decimal[]>(1));
        Assert.Equal(new decimal[] { 123456792m, 1000.5m, 0.007812m }, converter.Get<decimal[]>(3));
        AssertArrayReadFails(() => converter.Get<decimal[]>(2));
        AssertArrayReadFails(() => converter.Get<decimal?[]>(2));

        Assert.Equal(new object[] { 1.5m, 2.25m, -3.125m }, converter.Get<object[]>(0));
        Assert.Equal(new object[] { 0.1m, 10000000000m, 0m }, converter.Get<object[]>(1));
        Assert.Equal(new object[] { 1.0000000150474662E+30d, 0m, 0m }, converter.Get<object[]>(2));
        Assert.Equal(new object[] { 5E-05d, 0.0001m, 0m }, converter.Get<object[]>(4));
        AssertArrayReadFails(() => converter.Get<decimal[]>(4));

        Assert.Equal(new float?[] { 1.5f, 2.25f, -3.125f }, converter.Get<float?[]>(0));
        Assert.Equal(new float?[] { 0.1f, 1e10f, 0f }, converter.Get<float?[]>(1));
        Assert.Equal(new double?[] { 0.1d, 1e10d, 0d }, converter.Get<double?[]>(1));
        var negativeZero = Assert.IsType<double?[]>(converter.Get<double?[]>(2));
        Assert.Equal(new double?[] { 1.0000000150474662E+30d, 0d, 0d }, negativeZero);
        Assert.Equal(0L, BitConverter.DoubleToInt64Bits(Assert.NotNull(negativeZero[1])));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowFloatVectorReadsAnExponentElementAsADoubleObjectAndNotAsDecimal()
    {
        InCulture(CultureInfo.GetCultureInfo("pl-PL"), () =>
        {
            var converter = BindFloats(old: true, ResultShape.Arrow, 3,
                [1.5f, 2.25f, -3.125f],
                [0.1f, 1e10f, 1e-10f],
                [1e30f, -1e-30f, 0f],
                [0.00005f, 0.0001f, 1000.5f]);

            Assert.Equal(new object[] { 5E-05d, 0.0001m, 1000.5m }, converter.Get<object[]>(3));
            AssertArrayReadFails(() => converter.Get<decimal[]>(3));
            Assert.Equal(new decimal[] { 1.5m, 2.25m, -3.125m }, converter.Get<decimal[]>(0));
            Assert.Equal(new decimal?[] { 1.5m, 2.25m, -3.125m }, converter.Get<decimal?[]>(0));
            AssertArrayReadFails(() => converter.Get<decimal[]>(1));
            AssertArrayReadFails(() => converter.Get<decimal[]>(2));

            Assert.Equal(new object[] { 1.5m, 2.25m, -3.125m }, converter.Get<object[]>(0));
            Assert.Equal(new object[] { 0.1m, 10000000000m, 1e-10d }, converter.Get<object[]>(1));
            Assert.Equal(new object[] { 1e30d, -1e-30d, 0m }, converter.Get<object[]>(2));

            Assert.Equal(new float?[] { 0.1f, 1e10f, 1e-10f }, converter.Get<float?[]>(1));
            Assert.Equal(new double?[] { 1e30d, -1e-30d, 0d }, converter.Get<double?[]>(2));
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void NullReadsAsANullArrayOfEveryReadableElementType(bool old, bool arrow)
    {
        var ints = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        ints.Bind(UnitBatches.IntVectors(3, [null]));
        var floats = BindFloats(old, Shape(arrow), 3, [null]);

        foreach (var converter in new[] { ints, floats })
        {
            Assert.Null(converter.Get<int[]>(0));
            Assert.Null(converter.Get<long[]>(0));
            Assert.Null(converter.Get<float[]>(0));
            Assert.Null(converter.Get<double[]>(0));
            Assert.Null(converter.Get<short[]>(0));
            Assert.Null(converter.Get<ushort[]>(0));
            Assert.Null(converter.Get<byte[]>(0));
            Assert.Null(converter.Get<sbyte[]>(0));
            Assert.Null(converter.Get<int?[]>(0));
            Assert.Null(converter.Get<long?[]>(0));
            Assert.Null(converter.Get<short?[]>(0));
            Assert.Null(converter.Get<ushort?[]>(0));
            Assert.Null(converter.Get<byte?[]>(0));
            Assert.Null(converter.Get<sbyte?[]>(0));
            Assert.Null(converter.Get<float?[]>(0));
            Assert.Null(converter.Get<double?[]>(0));
            Assert.Null(converter.Get<decimal[]>(0));
            Assert.Null(converter.Get<decimal?[]>(0));
            Assert.Null(converter.Get<object[]>(0));
            AssertFailsForNull(() => converter.Get<string[]>(0), typeof(string[]));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    public void DefaultCharAndBooleanFail(bool old, bool arrow)
    {
        Skip.OnOldDriver("BD#vector-get-char-get-boolean-throw", "pins the new driver's behavior");

        var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(UnitBatches.IntVectors(1, [7]));

        AssertFailsForValue(() => converter.Get<char>(0), typeof(char));
        AssertFailsForValue(() => converter.Get<bool>(0), typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public void OldCharIsTheOpeningBracket(bool arrow)
    {
        var converter = BindFloats(old: true, Shape(arrow), 1, [1.5f]);

        Assert.Equal('[', converter.Get<char>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonBooleanIsFalseAndOldArrowBooleanFails()
    {
        var json = BindFloats(old: true, ResultShape.Json, 1, [1.5f]);
        var arrow = BindFloats(old: true, ResultShape.Arrow, 1, [1.5f]);

        Assert.False(json.Get<bool>(0));
        AssertFailsForValue(() => arrow.Get<bool>(0), typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void NumbersGuidDateTimeAndTimeSpanFail(bool old, bool arrow)
    {
        var converter = BindFloats(old, Shape(arrow), 1, [1.5f]);

        AssertFailsForValue(() => converter.Get<byte>(0), typeof(byte));
        AssertFailsForValue(() => converter.Get<short>(0), typeof(short));
        AssertFailsForValue(() => converter.Get<int>(0), typeof(int));
        AssertFailsForValue(() => converter.Get<long>(0), typeof(long));
        AssertFailsForValue(() => converter.Get<decimal>(0), typeof(decimal));
        AssertFailsForValue(() => converter.Get<double>(0), typeof(double));
        AssertFailsForValue(() => converter.Get<float>(0), typeof(float));
        AssertFailsForValue(() => converter.Get<Guid>(0), typeof(Guid));
        AssertFailsForValue(() => converter.Get<DateTime>(0), typeof(DateTime));
        AssertFailsForValue(() => converter.Get<TimeSpan>(0), typeof(TimeSpan));
        AssertFailsForValue(() => converter.Get<DateTimeOffset>(0), typeof(DateTimeOffset));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public void NullIsDbNullAndEveryTypedAndCopyGetterFails(bool old, bool arrow)
    {
        var converter = BindFloats(old, Shape(arrow), 3, [null]);

        AssertNullValue(converter);
        AssertTypedGettersFailForNull(converter);
        AssertFailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), typeof(byte[]));
        AssertFailsForNull(() => converter.GetChars(0, 0, null, 0, 0), typeof(char[]));
        AssertFailsForNull(() => converter.GetBytes(0, 0, new byte[1], 0, 1), typeof(byte[]));
        AssertFailsForNull(() => converter.GetChars(0, 0, new char[1], 0, 1), typeof(char[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNullCopiesNothingAndEveryTypedGetterFails()
    {
        var converter = BindFloats(old: true, ResultShape.Arrow, 3, [null]);

        AssertNullValue(converter);
        AssertTypedGettersFailForNull(converter);
        Assert.Equal(0L, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0L, converter.GetChars(0, 0, null, 0, 0));
        var bytes = new byte[] { 7 };
        var chars = new[] { '#' };
        Assert.Equal(0L, converter.GetBytes(0, 0, bytes, 0, 1));
        Assert.Equal(0L, converter.GetChars(0, 0, chars, 0, 1));
        Assert.Equal(new byte[] { 7 }, bytes);
        Assert.Equal(new[] { '#' }, chars);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void SlicedArrayIsReadFromItsOffset(bool old, bool arrow)
    {
        InCulture(CultureInfo.InvariantCulture, () =>
        {
            var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
            var vectors = UnitBatches.IntVectors(2, [1, 2], [3, 4], null, [5, 6], [7, 8]);
            converter.Bind(ArrowArrayFactory.Slice(vectors, 1, 3));

            Assert.Equal("[3,4]", converter.Get<string>(0));
            Assert.Equal(new[] { 3, 4 }, converter.Get<int[]>(0));
            Assert.True(converter.IsNull(1));
            Assert.Null(converter.Get<string>(1));
            Assert.Equal("[5,6]", converter.Get<string>(2));
            Assert.Equal(new[] { 5L, 6L }, converter.Get<long[]>(2));
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void EveryRowOfAMaximumDimensionVectorIsReadAtItsIndex(bool old, bool arrow)
    {
        const int Dimension = 4096;
        var first = Enumerable.Range(0, Dimension).Select(static i => i / 8f).ToArray();
        var second = first.Select(static value => -1f - value).ToArray();
        InCulture(CultureInfo.InvariantCulture, () =>
        {
            var converter = BindFloats(old, Shape(arrow), Dimension, first, second);

            Assert.Equal(first, converter.Get<float[]>(0));
            Assert.Equal(second, converter.Get<float[]>(1));
            var text = converter.Get<string>(1);
            Assert.NotNull(text);
            Assert.StartsWith("[-1.000000,-1.125000,-1.250000,", text, StringComparison.Ordinal);
            Assert.EndsWith(",-512.750000,-512.875000]", text, StringComparison.Ordinal);
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void RebindReadsTheNextBatchAndItsElementType(bool old, bool arrow)
    {
        InCulture(CultureInfo.InvariantCulture, () =>
        {
            var converter = new VectorColumnConverter(new ConversionOptions(old, Shape(arrow)));
            converter.Bind(UnitBatches.IntVectors(2, [1, 2]));
            Assert.Equal("[1,2]", converter.Get<string>(0));
            AssertCopies(converter, 0, "[1,2]");

            converter.Bind(UnitBatches.FloatVectors(1, [1.5f]));

            Assert.Equal("[1.500000]", converter.Get<string>(0));
            AssertCopies(converter, 0, "[1.500000]");
            Assert.Equal(new[] { 1.5f }, converter.Get<float[]>(0));
            if (old)
                AssertArrayReadFails(() => converter.Get<int[]>(0));
            else
                AssertElementReadFails(() => converter.Get<int[]>(0), 0);

            converter.Bind(UnitBatches.IntVectors(3, [7, 8, 9]));

            Assert.Equal(new[] { 7, 8, 9 }, converter.Get<int[]>(0));
            AssertStructuredReadFails(() => converter.Get<float[]>(0), "fixed", "System.Single");
        });
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void UnbindDropsTheBatch(bool old, bool arrow)
    {
        var converter = BindFloats(old, Shape(arrow), 1, [1.5f]);
        converter.Unbind();

        AssertNullValue(converter);
        Assert.Null(converter.Get<float[]>(0));
        AssertFailsForNull(() => converter.Get<char>(0), typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnInt64ArrayIsAnInternalErrorAndLeavesTheConverterUnbound()
    {
        var converter = BindFloats(old: false, ResultShape.Arrow, 1, [1.5f]);

        AssertUnexpectedArrowType(converter, UnitBatches.Int64(1), "int64");

        AssertNullValue(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAListOfAnotherElementTypeIsAnInternalError()
    {
        var converter = new VectorColumnConverter(new ConversionOptions(true, ResultShape.Json));
        var type = new FixedSizeListType(new Field("item", Int64Type.Default, nullable: false), 1);
        var list = new FixedSizeListArray(type, 1, UnitBatches.Int64(1), ArrowBuffer.Empty);

        AssertUnexpectedArrowType(converter, list, "fixed_size_list");
    }

    private static void AssertIntVectorRejectsNonIntegerElementTypes(VectorColumnConverter converter)
    {
        AssertStructuredReadFails(() => converter.Get<float[]>(0), "fixed", "System.Single");
        AssertStructuredReadFails(() => converter.Get<double[]>(0), "fixed", "System.Double");
        AssertStructuredReadFails(() => converter.Get<decimal[]>(0), "fixed", "System.Decimal");
        AssertStructuredReadFails(() => converter.Get<float?[]>(0), "fixed", "System.Nullable`1[System.Single]");
        AssertStructuredReadFails(() => converter.Get<double?[]>(0), "fixed", "System.Nullable`1[System.Double]");
        AssertStructuredReadFails(() => converter.Get<decimal?[]>(0), "fixed", "System.Nullable`1[System.Decimal]");
        AssertStructuredReadFails(() => converter.Get<object[]>(0), "fixed", "System.Object");
        AssertStructuredReadFails(() => converter.Get<string[]>(0), "fixed", "System.String");
    }

    private static void AssertFloatVectorRejectsIntegerAndStringElementTypes(VectorColumnConverter converter, bool old)
    {
        Action<Func<object?>> integerRead = old ? AssertArrayReadFails : read => AssertElementReadFails(read, 0);
        integerRead(() => converter.Get<int[]>(0));
        integerRead(() => converter.Get<long[]>(0));
        integerRead(() => converter.Get<short[]>(0));
        integerRead(() => converter.Get<byte[]>(0));
        integerRead(() => converter.Get<int?[]>(0));
        AssertArrayReadFails(() => converter.Get<string[]>(0));
    }

    private static void AssertTypedGettersFailForNull(VectorColumnConverter converter)
    {
        AssertFailsForNull(() => converter.Get<char>(0), typeof(char));
        AssertFailsForNull(() => converter.Get<bool>(0), typeof(bool));
        AssertFailsForNull(() => converter.Get<byte>(0), typeof(byte));
        AssertFailsForNull(() => converter.Get<short>(0), typeof(short));
        AssertFailsForNull(() => converter.Get<int>(0), typeof(int));
        AssertFailsForNull(() => converter.Get<long>(0), typeof(long));
        AssertFailsForNull(() => converter.Get<decimal>(0), typeof(decimal));
        AssertFailsForNull(() => converter.Get<double>(0), typeof(double));
        AssertFailsForNull(() => converter.Get<float>(0), typeof(float));
        AssertFailsForNull(() => converter.Get<Guid>(0), typeof(Guid));
        AssertFailsForNull(() => converter.Get<DateTime>(0), typeof(DateTime));
        AssertFailsForNull(() => converter.Get<TimeSpan>(0), typeof(TimeSpan));
        AssertFailsForNull(() => converter.Get<DateTimeOffset>(0), typeof(DateTimeOffset));
    }

    private static void AssertNullValue(VectorColumnConverter converter)
    {
        Assert.True(converter.IsNull(0));
        Assert.True(converter.IsDbNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Same(DBNull.Value, converter.Get<object>(0));
        Assert.Null(converter.Get<string>(0));
    }

    private static void AssertFailsForValue(Func<object?> read, Type target) => AssertFails(read, target, HiddenValue);

    private static void AssertFailsForNull(Func<object?> read, Type target) => AssertFails(read, target, "NULL");

    private static void AssertFails(Func<object?> read, Type target, string data)
    {
        var exception = ConversionAssert.Fails(read, "VECTOR", target);

        Assert.Equal(data, exception.Args[0]);
        Assert.Null(exception.InnerException);
        Assert.Equal(270003, exception.VendorCode);
        Assert.Equal($"Failed to convert data {data} from type VECTOR to type {target.Name}.", exception.PublicMessage);
    }

    private static void AssertStructuredReadFails(Func<object?> read, string subtype, string elementType, int index = 0)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => read());

        Assert.Equal(SFError.STRUCTURED_TYPE_READ_DETAILED_ERROR, exception.Error);
        Assert.Equal(270062, exception.VendorCode);
        Assert.Equal(new object[] { $"when reading path $[{index}]", $"Could not read {subtype} type into {elementType}" }, exception.Args);
    }

    private static void AssertElementReadFails(Func<object?> read, int index)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => read());

        Assert.Equal(SFError.STRUCTURED_TYPE_READ_ERROR, exception.Error);
        Assert.Equal(270061, exception.VendorCode);
        Assert.Equal(new object[] { $"when reading path $[{index}]" }, exception.Args);
    }

    private static void AssertArrayReadFails(Func<object?> read)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => read());

        Assert.Equal(SFError.STRUCTURED_TYPE_READ_ERROR, exception.Error);
        Assert.Equal(270061, exception.VendorCode);
        Assert.Equal(new object[] { "when getting an array" }, exception.Args);
    }

    private static void AssertUnexpectedArrowType(VectorColumnConverter converter, IArrowArray array, string arrowType)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(array));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(270001, exception.VendorCode);
        Assert.Equal($"Unexpected Arrow type {arrowType} for a VECTOR column.", Assert.Single(exception.Args));
    }

    private static void AssertCopies(VectorColumnConverter converter, int row, string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        Assert.Equal(bytes.LongLength, converter.GetBytes(row, 0, null, 0, 0));
        Assert.Equal(text.Length, (int)converter.GetChars(row, 0, null, 0, 0));

        for (var offset = 0; offset <= text.Length; offset++)
        {
            var count = text.Length - offset;

            var byteBuffer = Enumerable.Repeat((byte)'#', count + 1).ToArray();
            Assert.Equal(count, converter.GetBytes(row, offset, byteBuffer, 1, count));
            var expectedBytes = Enumerable.Repeat((byte)'#', count + 1).ToArray();
            System.Array.Copy(bytes, offset, expectedBytes, 1, count);
            Assert.Equal(expectedBytes, byteBuffer);

            var charBuffer = Enumerable.Repeat('#', count + 1).ToArray();
            Assert.Equal(count, converter.GetChars(row, offset, charBuffer, 1, count));
            var expectedChars = Enumerable.Repeat('#', count + 1).ToArray();
            text.CopyTo(offset, expectedChars, 1, count);
            Assert.Equal(expectedChars, charBuffer);
        }

        Assert.Equal(
            "dataOffset",
            Assert.Throws<ArgumentException>(() => converter.GetChars(row, text.Length + 1L, new char[1], 0, 1)).ParamName);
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

    private static ResultShape Shape(bool arrow) => arrow ? ResultShape.Arrow : ResultShape.Json;

    private static VectorColumnConverter BindFloats(bool old, ResultShape shape, int dimension, params float[]?[] rows)
    {
        var converter = new VectorColumnConverter(new ConversionOptions(old, shape));
        converter.Bind(UnitBatches.FloatVectors(dimension, rows));
        return converter;
    }
}
