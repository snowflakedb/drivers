extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class RealGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;
    private const string LostJsonText =
        "TODO(SNOW-4733802) sf_core parses a JSON REAL cell into a double, so old JSON mode cannot rebuild the server text";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected RealGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    [SnowflakeFact]
    public async Task MetadataIsRealAsync()
    {
        await OnRowAsync("0::REAL AS COL", reader =>
        {
            Assert.Equal(typeof(double), reader.GetFieldType(0));
            Assert.Equal("REAL", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("COL", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(double), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.REAL, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", 0d)]
    [InlineData("'-0'::REAL", -0.0d)]
    [InlineData("0.1::REAL", 0.1d)]
    [InlineData("0.5::REAL", 0.5d)]
    [InlineData("1.5::REAL", 1.5d)]
    [InlineData("2.5::REAL", 2.5d)]
    [InlineData("-2.5::REAL", -2.5d)]
    [InlineData("-1.5::REAL", -1.5d)]
    [InlineData("255::REAL", 255d)]
    [InlineData("256::REAL", 256d)]
    [InlineData("2147483648::REAL", 2147483648d)]
    [InlineData("1e15::REAL", 1e15d)]
    [InlineData("1e300::REAL", 1e300d)]
    [InlineData("1e-300::REAL", 1e-300d)]
    public async Task GetValueAndGetDoubleAreTheDoubleAsync(string sql, double expected)
    {
        await OnRowAsync(sql, reader =>
        {
            Assert.Equal(expected, Assert.IsType<double>(reader.GetValue(0)));
            Assert.Equal(expected, reader.GetDouble(0));
            if (expected == 0d)
            {
                Assert.Equal(HasNegativeSign(expected), HasNegativeSign((double)reader.GetValue(0)));
                Assert.Equal(HasNegativeSign(expected), HasNegativeSign(reader.GetDouble(0)));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("PI()", "3.141592653589793", "3.141592654")]
    [InlineData("1::REAL/3", "0.3333333333333333", "0.3333333333")]
    [InlineData("1234567890123456::REAL", "1234567890123456", "1234567890123460")]
    [InlineData("9007199254740993::REAL", "9007199254740992", "9007199254740990")]
    [InlineData("2.2250738585072014e-308::REAL", "2.2250738585072014E-308", "2.225073859E-308")]
    public async Task PayloadDoublesFollowTheResultShapeAsync(string sql, string arrow, string json)
    {
        await OnRowAsync(sql, reader =>
        {
            var expected = double.Parse(ResultFormatLane.IsJson ? json : arrow, CultureInfo.InvariantCulture);
            Assert.Equal(expected, reader.GetDouble(0));
            Assert.Equal(expected, Assert.IsType<double>(reader.GetValue(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.7976931348623157e308::REAL", true)]
    [InlineData("-1.7976931348623157e308::REAL", false)]
    public async Task ExtremeMagnitudeFollowsThePayloadAsync(string sql, bool positive)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.OldDriverOnly("BD#real-infinity-is-a-double") && ResultFormatLane.IsJson && RuntimeNumbers.ParseOverflowThrows)
            {
                Assert.Throws<OverflowException>(() => reader.GetValue(0));
                Assert.Throws<OverflowException>(() => reader.GetDouble(0));
                return;
            }

            var value = Assert.IsType<double>(reader.GetValue(0));
            if (ResultFormatLane.IsJson)
                Assert.Equal(positive, double.IsPositiveInfinity(value));
            else if (positive)
                Assert.Equal(double.MaxValue, value);
            else
                Assert.Equal(double.MinValue, value);

            Assert.Equal(value, reader.GetDouble(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NanIsNanAsync()
    {
        await OnRowAsync("'NaN'::REAL", reader =>
        {
            Assert.True(double.IsNaN(Assert.IsType<double>(reader.GetValue(0))));
            Assert.True(double.IsNaN(reader.GetDouble(0)));
            Assert.True(float.IsNaN(reader.GetFloat(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("'inf'::REAL", true)]
    [InlineData("'-inf'::REAL", false)]
    public async Task GetValueOfInfinityAsync(string sql, bool positive)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-infinity-is-a-double") && ResultFormatLane.IsJson)
            {
                AssertSign(reader.GetValue(0), positive);
                AssertSign(reader.GetDouble(0), positive);
                AssertSign(reader.GetFieldValue<double>(0), positive);
                AssertSign(reader.GetFieldValue<object>(0), positive);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetValue(0));
                Assert.Throws<FormatException>(() => reader.GetDouble(0));
                Assert.Throws<FormatException>(() => reader.GetFieldValue<double>(0));
                Assert.Throws<FormatException>(() => reader.GetFieldValue<object>(0));
                return;
            }

            AssertSign(reader.GetValue(0), positive);
            AssertSign(reader.GetDouble(0), positive);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL")]
    [InlineData("1e300::REAL")]
    [InlineData("-1e300::REAL")]
    [InlineData("1e-300::REAL")]
    [InlineData("2147483648::REAL")]
    [InlineData("1.7976931348623157e308::REAL")]
    public async Task GetFloatNarrowsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.OldDriverOnly("BD#real-get-float-finite-or-fail") && ResultFormatLane.IsJson && RuntimeNumbers.ParseOverflowThrows && float.IsInfinity((float)Literal(sql)))
            {
                Assert.Throws<OverflowException>(() => reader.GetFloat(0));
                return;
            }

            var value = reader.GetDouble(0);
            var finitePastTheFloatRange = IsFinite(value) && float.IsInfinity((float)value);
            if (BehaviorDifference.NewDriverOnly("BD#real-get-float-finite-or-fail") && finitePastTheFloatRange && (!OldConversionsFlag.IsEnabled || (ResultFormatLane.IsJson && RuntimeNumbers.ParseOverflowThrows)))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetFloat(0), InvalidDataConversion);
                return;
            }

            Assert.Equal((float)value, reader.GetFloat(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("'inf'::REAL", true)]
    [InlineData("'-inf'::REAL", false)]
    public async Task GetFloatOfInfinityAsync(string sql, bool positive)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-infinity-is-a-double") && ResultFormatLane.IsJson)
            {
                AssertSign(reader.GetFloat(0), positive);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetFloat(0));
                return;
            }

            AssertSign(reader.GetFloat(0), positive);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", "0")]
    [InlineData("'-0'::REAL", "0")]
    [InlineData("0.1::REAL", "0.1")]
    [InlineData("1.5::REAL", "1.5")]
    [InlineData("2.5::REAL", "2.5")]
    [InlineData("-2.5::REAL", "-2.5")]
    [InlineData("255::REAL", "255")]
    [InlineData("2147483648::REAL", "2147483648")]
    public async Task GetDecimalAgreesAsync(string sql, string text)
    {
        var expected = decimal.Parse(text, CultureInfo.InvariantCulture);
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-get-decimal-nearest") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                Assert.Equal(expected, reader.GetDecimal(0));
                return;
            }

            Assert.Equal(ResultFormatLane.IsJson ? expected : (decimal)reader.GetDouble(0), reader.GetDecimal(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetDecimalOfPiKeepsTheRoundTripDigitsInDefaultModeAsync()
    {
        await OnRowAsync("PI()", reader =>
        {
            var value = reader.GetDouble(0);
            var roundTrip = decimal.Parse(DoubleFormatHelper.ToRoundTripString(value), NumberStyles.Float, CultureInfo.InvariantCulture);
            if (BehaviorDifference.NewDriverOnly("BD#real-get-decimal-nearest") && !OldConversionsFlag.IsEnabled && roundTrip != (decimal)value)
            {
                Assert.Equal(roundTrip, reader.GetDecimal(0));
                return;
            }

            Assert.Equal(ResultFormatLane.IsJson ? roundTrip : (decimal)value, reader.GetDecimal(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetDecimalOfTheValuePastTheMantissaAsync()
    {
        await OnRowAsync("9007199254740993::REAL", reader =>
        {
            var value = reader.GetDouble(0);
            var roundTrip = decimal.Parse(DoubleFormatHelper.ToRoundTripString(value), NumberStyles.Float, CultureInfo.InvariantCulture);
            if (BehaviorDifference.NewDriverOnly("BD#real-get-decimal-nearest") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                Assert.Equal(roundTrip, reader.GetDecimal(0));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetDecimal(0));
                return;
            }

            Assert.Equal((decimal)value, reader.GetDecimal(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1e15::REAL")]
    [InlineData("1e300::REAL")]
    [InlineData("1e-300::REAL")]
    [InlineData("2.2250738585072014e-308::REAL")]
    [InlineData("1234567890123456::REAL")]
    [InlineData("1.7976931348623157e308::REAL")]
    [InlineData("-1.7976931348623157e308::REAL")]
    [InlineData("'NaN'::REAL")]
    [InlineData("'inf'::REAL")]
    [InlineData("'-inf'::REAL")]
    public async Task GetDecimalRejectsOrUnderflowsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-get-decimal-nearest") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                var value = reader.GetDouble(0);
                if (!IsFinite(value) || Math.Abs(value) > (double)decimal.MaxValue)
                    GetterMatrix.AssertSnowflakeError(() => reader.GetDecimal(0), InvalidDataConversion);
                else
                    Assert.Equal(DecimalOfRoundTrip(value), reader.GetDecimal(0));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetDecimal(0));
                return;
            }

            var arrow = reader.GetDouble(0);
            if (!IsFinite(arrow) || Math.Abs(arrow) > (double)decimal.MaxValue)
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(OverflowException), typeof(OverflowException));
            else
                Assert.Equal((decimal)arrow, reader.GetDecimal(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", 0)]
    [InlineData("'-0'::REAL", 0)]
    [InlineData("255::REAL", 255)]
    [InlineData("256::REAL", 256)]
    [InlineData("2.0::REAL", 2)]
    public async Task IntegralValuesAgreeAcrossModesAsync(string sql, int expected)
    {
        await OnRowAsync(sql, reader =>
        {
            Assert.Equal((short)expected, reader.GetInt16(0));
            Assert.Equal(expected, reader.GetInt32(0));
            Assert.Equal(expected, reader.GetInt64(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task Int64OfAValuePastInt32IsExactAndNarrowerGettersOverflowAsync()
    {
        await OnRowAsync("2147483648::REAL", reader =>
        {
            Assert.Equal(2147483648L, reader.GetInt64(0));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(OverflowException), typeof(OverflowException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(OverflowException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0.1::REAL", 0)]
    [InlineData("0.5::REAL", 0)]
    [InlineData("1.5::REAL", 2)]
    [InlineData("2.5::REAL", 2)]
    [InlineData("-1.5::REAL", -2)]
    [InlineData("-2.5::REAL", -2)]
    [InlineData("PI()", 3)]
    public async Task FractionalIntegersFailUnlessOldArrowRoundsAsync(string sql, int rounded)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-integer-getters-exact-or-fail") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetInt32(0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetInt16(0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetInt64(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<FormatException>(() => reader.GetInt32(0));
                Assert.Throws<FormatException>(() => reader.GetInt64(0));
                return;
            }

            Assert.Equal(rounded, reader.GetInt32(0));
            Assert.Equal(rounded, reader.GetInt16(0));
            Assert.Equal(rounded, reader.GetInt64(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1e15::REAL", 1000000000000000L)]
    [InlineData("1234567890123456::REAL", 1234567890123456L)]
    [InlineData("9007199254740993::REAL", 9007199254740992L)]
    public async Task Int64OfAWideIntegralValueAsync(string sql, long arrow)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-integer-getters-exact-or-fail") && ResultFormatLane.IsJson)
            {
                Assert.Equal((long)reader.GetDouble(0), reader.GetInt64(0));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetInt64(0));
                return;
            }

            Assert.Equal(arrow, reader.GetInt64(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1e300::REAL")]
    [InlineData("'NaN'::REAL")]
    [InlineData("'inf'::REAL")]
    [InlineData("1.7976931348623157e308::REAL")]
    public async Task Int64RejectsValuesOutsideTheRangeAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-integer-getters-exact-or-fail"))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetInt64(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson && sql == "1e300::REAL")
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetInt64(0));
                return;
            }

            if (ResultFormatLane.IsJson)
                Assert.Throws<FormatException>(() => reader.GetInt64(0));
            else
                Assert.Throws<OverflowException>(() => reader.GetInt64(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", 0)]
    [InlineData("'-0'::REAL", 0)]
    [InlineData("2.0::REAL", 2)]
    [InlineData("255::REAL", 255)]
    public async Task GetByteOfAnIntegralValueAsync(string sql, int expected)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !ResultFormatLane.IsJson)
            {
                Assert.Equal((byte)expected, reader.GetByte(0));
                return;
            }

            if (ResultFormatLane.IsJson)
                Assert.Equal((byte)expected, reader.GetByte(0));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL", typeof(FormatException))]
    [InlineData("256::REAL", typeof(OverflowException))]
    [InlineData("'NaN'::REAL", typeof(FormatException))]
    [InlineData("'inf'::REAL", typeof(FormatException))]
    public async Task GetByteRejectsAsync(string sql, Type jsonException)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetByte(0), jsonException, typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetByteOfAnExponentRejectsOnArrowAndCannotReproduceJsonAsync()
    {
        await OnRowAsync("1e15::REAL", AssertLostJsonByte, TestContext.Current.CancellationToken).ConfigureAwait(false);
        await OnRowAsync("1e300::REAL", AssertLostJsonByte, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task Int32OfOneE15CannotReproduceTheJsonTextAsync()
    {
        await OnRowAsync("1e15::REAL", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-integer-getters-exact-or-fail"))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetInt32(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                SkipLostJsonText();
                Assert.Throws<FormatException>(() => reader.GetInt32(0));
                return;
            }

            Assert.Throws<OverflowException>(() => reader.GetInt32(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", "0", false)]
    [InlineData("'-0'::REAL", "-0", false)]
    [InlineData("0.1::REAL", "0.1", false)]
    [InlineData("1.5::REAL", "1.5", false)]
    [InlineData("2.5::REAL", "2.5", false)]
    [InlineData("-2.5::REAL", "-2.5", false)]
    [InlineData("255::REAL", "255", false)]
    [InlineData("256::REAL", "256", false)]
    [InlineData("2147483648::REAL", "2147483648", false)]
    [InlineData("PI()", "3.141592654", false)]
    [InlineData("1::REAL/3", "0.3333333333", false)]
    [InlineData("'NaN'::REAL", "NaN", false)]
    [InlineData("1e15::REAL", "1e+15", true)]
    [InlineData("1e300::REAL", "1e+300", true)]
    [InlineData("1e-300::REAL", "1e-300", true)]
    [InlineData("2.2250738585072014e-308::REAL", "2.225073859e-308", true)]
    [InlineData("1234567890123456::REAL", "1.23456789012346e+15", true)]
    [InlineData("9007199254740993::REAL", "9.00719925474099e+15", true)]
    [InlineData("1.7976931348623157e308::REAL", "1.79769313486232e+308", true)]
    [InlineData("-1.7976931348623157e308::REAL", "-1.79769313486232e+308", true)]
    [InlineData("'inf'::REAL", "inf", true)]
    [InlineData("'-inf'::REAL", "-inf", true)]
    public async Task GetStringFollowsTheModeAsync(string sql, string jsonText, bool jsonTextLost)
    {
        await OnRowAsync(sql, reader => AssertText(reader, jsonText, jsonTextLost), TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", false, false)]
    [InlineData("'-0'::REAL", false, false)]
    [InlineData("1.5::REAL", true, false)]
    [InlineData("2.5::REAL", false, false)]
    [InlineData("0.5::REAL", false, false)]
    [InlineData("0.1::REAL", false, false)]
    [InlineData("255::REAL", false, false)]
    [InlineData("-2.5::REAL", false, false)]
    [InlineData("1e15::REAL", true, false)]
    [InlineData("1e300::REAL", true, false)]
    [InlineData("1e-300::REAL", true, false)]
    [InlineData("'NaN'::REAL", false, false)]
    [InlineData("'inf'::REAL", false, false)]
    [InlineData("'-inf'::REAL", false, false)]
    [InlineData("1.7976931348623157e308::REAL", true, true)]
    [InlineData("9007199254740993::REAL", false, false)]
    public async Task GetBooleanFollowsTheModeAsync(string sql, bool jsonTrue, bool jsonTextLost)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-get-boolean-nonzero") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                var value = reader.GetDouble(0);
                if (double.IsNaN(value))
                    GetterMatrix.AssertSnowflakeError(() => reader.GetBoolean(0), InvalidDataConversion);
                else
                    Assert.Equal(value != 0d, reader.GetBoolean(0));
                return;
            }

            if (ResultFormatLane.IsJson && jsonTextLost)
                SkipLostJsonText();

            if (ResultFormatLane.IsJson)
                Assert.Equal(jsonTrue, reader.GetBoolean(0));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("0::REAL", "0", false)]
    [InlineData("'-0'::REAL", "-0", false)]
    [InlineData("1.5::REAL", "1.5", false)]
    [InlineData("-2.5::REAL", "-2.5", false)]
    [InlineData("'NaN'::REAL", "NaN", false)]
    [InlineData("'inf'::REAL", "inf", true)]
    [InlineData("'-inf'::REAL", "-inf", false)]
    [InlineData("1e300::REAL", "1e+300", false)]
    [InlineData("1.7976931348623157e308::REAL", "1.79769313486232e+308", true)]
    [InlineData("-1.7976931348623157e308::REAL", "-1.79769313486232e+308", false)]
    public async Task GetCharFollowsTheModeAsync(string sql, string jsonText, bool jsonTextLost)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#real-get-char-throws") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetChar(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson && jsonTextLost)
                SkipLostJsonText();

            if (ResultFormatLane.IsJson)
                Assert.Equal(jsonText[0], reader.GetChar(0));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetChar(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL", 1.5d)]
    [InlineData("255::REAL", 255d)]
    [InlineData("'-0'::REAL", -0.0d)]
    public async Task GetFieldValueCastsGetValueAsync(string sql, double expected)
    {
        await OnRowAsync(sql, reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<double>(0));
            Assert.Equal(expected, Assert.IsType<double>(reader.GetFieldValue<object>(0)));
            if (expected == 0d)
                Assert.Equal(HasNegativeSign(expected), HasNegativeSign(reader.GetFieldValue<double>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL")]
    [InlineData("'NaN'::REAL")]
    [InlineData("'inf'::REAL")]
    public async Task GetGuidFailsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL")]
    [InlineData("'inf'::REAL")]
    public async Task GetDateTimeFailsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion") && !ResultFormatLane.IsJson)
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson)
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(0), InvalidDataConversion);
            else
                Assert.Throws<InvalidCastException>(() => reader.GetDateTime(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL")]
    [InlineData("'NaN'::REAL")]
    public async Task GetTimeSpanFailsAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("1.5::REAL")]
    [InlineData("NULL::REAL")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), neu => neu.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), neu => neu.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<object>(0), neu => neu.GetObject<object>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullRowAsync()
    {
        await OnRowAsync("NULL::REAL", reader =>
        {
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(string.Empty, reader.GetTextReader(0).ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));

            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));

            if (BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetBytes(0, 0, null, 0, 0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetChars(0, 0, null, 0, 0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetStream(0), InvalidDataConversion);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
                return;
            }

            Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
            using var stream = reader.GetStream(0);
            Assert.Equal(-1, stream.ReadByte());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private static void ReadTimeSpan(DbDataReader reader)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetTimeSpan(0);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);
    }

    private static void ReadStructured(
        DbDataReader reader,
        Action<OldSnowflakeDbDataReader> readOld,
        Action<SnowflakeDbDataReader> readNew)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            readOld(oldReader);
        else
            readNew(Assert.IsType<SnowflakeDbDataReader>(reader));
    }

    private static void AssertLostJsonByte(DbDataReader reader)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            GetterMatrix.AssertSnowflakeError(() => reader.GetByte(0), InvalidDataConversion);
            return;
        }

        if (ResultFormatLane.IsJson)
        {
            SkipLostJsonText();
            Assert.Throws<FormatException>(() => reader.GetByte(0));
            return;
        }

        Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
    }

    private Task OnRowAsync(string sql, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowAsync(_fixture, _output, sql, assert, cancellationToken);

    private static void SkipLostJsonText() =>
        Skip.When(
            OldConversionsFlag.IsOldJsonOnNewDriver,
            LostJsonText);

    private static bool IsFinite(double value) => !double.IsNaN(value) && !double.IsInfinity(value);

    private static double Literal(string sql) =>
        double.Parse(sql.Substring(0, sql.IndexOf("::", StringComparison.Ordinal)), NumberStyles.Float, CultureInfo.InvariantCulture);

    private static bool HasNegativeSign(double value) => BitConverter.DoubleToInt64Bits(value) < 0;

    private static decimal DecimalOfRoundTrip(double value) =>
        decimal.Parse(DoubleFormatHelper.ToRoundTripString(value), NumberStyles.Float, CultureInfo.InvariantCulture);

    private static void AssertSign(object? value, bool positive)
    {
        var number = Assert.IsType<double>(value is float single ? (double)single : value);
        if (value is float)
        {
            Assert.Equal(positive, float.IsPositiveInfinity((float)value));
            return;
        }

        Assert.Equal(positive, double.IsPositiveInfinity(number));
        Assert.Equal(!positive, double.IsNegativeInfinity(number));
    }

    private static void AssertText(DbDataReader reader, string jsonText, bool jsonTextLost)
    {
        if (BehaviorDifference.NewDriverOnly("BD#real-get-string-round-trip") && !OldConversionsFlag.IsEnabled)
        {
            var arrived = DoubleFormatHelper.ToRoundTripString(reader.GetDouble(0));
            var old = ResultFormatLane.IsJson
                ? jsonText
                : Convert.ToString(reader.GetDouble(0), CultureInfo.CurrentCulture);
            if (!string.Equals(arrived, old, StringComparison.Ordinal))
            {
                AssertRendered(reader, arrived);
                GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(arrived));
                GetterMatrix.AssertChars(reader, 0, arrived);
                return;
            }
        }

        if (ResultFormatLane.IsJson && jsonTextLost)
            SkipLostJsonText();

        if (ResultFormatLane.IsJson)
        {
            AssertRendered(reader, jsonText);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(jsonText));
            GetterMatrix.AssertChars(reader, 0, jsonText);
            return;
        }

        var arrow = Convert.ToString(reader.GetDouble(0), CultureInfo.CurrentCulture);
        AssertRendered(reader, arrow);
        var bytes = arrow.Any(static c => c > 127) ? Encoding.ASCII.GetBytes(arrow) : Encoding.UTF8.GetBytes(arrow);
        GetterMatrix.AssertBytes(reader, 0, bytes);
        GetterMatrix.AssertChars(reader, 0, arrow);
    }

    private static void AssertRendered(DbDataReader reader, string text)
    {
        Assert.Equal(text, reader.GetString(0));
        Assert.Equal(text, reader.GetTextReader(0).ReadToEnd());
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class RealGetterMatrixTest : RealGetterMatrixTestBase
{
    public RealGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class RealGetterMatrixOldConversionsTest : RealGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public RealGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
