using System.Data.Common;
using System.Globalization;
using System.Numerics;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Text;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// FIXED getter results. Default mode is one result for both shapes.
/// Old-conversions mode, and the old driver, follow the result shape.
/// </summary>
public abstract class FixedGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredTypeError = 270062;
    private const int ColumnScale = 2;
    private const string FixedTypeName = "FIXED";

    private static readonly IntegerSample[] ScaleZero =
    [
        new("0", 0L, true, false, '0', "0", "0"),
        new("1", 1L, true, true, '1', "1", "1"),
        new("-1", -1L, true, false, '-', "-1", "-1"),
        new("255", 255L, true, false, '2', "255", "255"),
        new("256", 256L, true, false, '2', "256", "256"),
        new("-129", -129L, true, false, '-', "-129", "-129"),
        new("32767", 32767L, true, false, '3', "32767", "32767"),
        new("32768", 32768L, true, false, '3', "32768", "32768"),
        new("2147483647", 2147483647L, true, false, '2', "2147483647", "2.1474836E+09"),
        new("2147483648", 2147483648L, true, false, '2', "2147483648", "2.1474836E+09"),
        new("9223372036854775807", long.MaxValue, true, false, '9', "9.223372036854776E+18", "9.223372E+18"),
        new("-9223372036854775808", long.MinValue, true, false, '-', "-9.223372036854776E+18", "-9.223372E+18"),
        new("9223372036854775808", null, true, false, '9', "9.223372036854776E+18", "9.223372E+18"),
        new("10000000000000000000000000000", null, true, true, '1', "1E+28", "1E+28"),
        new("1000000000000000000000000000000", null, false, true, '1', "1E+30", "1E+30"),
        new("99999999999999999999999999999999999999", null, false, false, '9', "1E+38", "1E+38"),
    ];

    private static readonly ScaledSample[] ScaleTwo =
    [
        new("1.50", "1.5", 1L, null, true, true, '1', "1.5", 1),
        new("2.50", "2.5", 2L, null, true, false, '2', "2.5", 1),
        new("-2.50", "-2.5", -2L, null, true, false, '-', "-2.5", 1),
        new("1.99", "1.99", 1L, null, true, true, '1', "1.99", 2),
        new("0.00", "0", 0L, 0L, false, false, '0', "0", 0),
        new("2.00", "2", 2L, 2L, true, false, '2', "2", 0),
    ];

    private readonly ITestOutputHelper _output;
    private readonly ITFixture _fixture;

    protected FixedGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // Scenario: NUMBER(38,0) and a value outside decimal report field type Int64
    [SnowflakeFact]
    public async Task ScaleZeroFieldTypeIsInt64Async()
    {
        // Given NUMBER(38,0) values inside long and outside decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "1::NUMBER(38,0), 99999999999999999999999999999999999999::NUMBER(38,0)", reader =>
        {
            // Then both columns are Int64 and the type name is FIXED
            Assert.Equal(typeof(long), reader.GetFieldType(0));
            Assert.Equal(typeof(long), reader.GetFieldType(1));
            Assert.Equal(FixedTypeName, reader.GetDataTypeName(0));
            Assert.Equal(FixedTypeName, reader.GetDataTypeName(1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: NUMBER with a positive scale reports field type Decimal
    [SnowflakeFact]
    public async Task PositiveScaleFieldTypeIsDecimalAsync()
    {
        // Given a NUMBER(10,2) value
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "1.50::NUMBER(10,2)", reader =>
        {
            // Then the field type is Decimal and the type name is FIXED
            Assert.Equal(typeof(decimal), reader.GetFieldType(0));
            Assert.Equal(FixedTypeName, reader.GetDataTypeName(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: the schema table describes NUMBER(38,0) as Int64 and NUMBER(10,2) as Decimal
    [SnowflakeFact]
    public async Task MetadataIsFixedAsync()
    {
        // Given a NUMBER(38,0) column and a NUMBER(10,2) column
        // When the schema table is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "1::NUMBER(38,0) AS N0, 1.50::NUMBER(10,2) AS N2", reader =>
        {
            // Then each row has the column name, the field type, FIXED, and the column precision and scale
            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            Assert.Equal(2, table.Rows.Count);
            AssertSchemaRow(table.Rows[0], "N0", typeof(long), 38, 0);
            AssertSchemaRow(table.Rows[1], "N2", typeof(decimal), 10, 2);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: INT synonyms are Int64 and NUMBER synonyms keep their scale
    [SnowflakeFact]
    public async Task SynonymsUseTheFixedFieldTypeAsync()
    {
        // Given INT synonyms and NUMBER synonyms at scale 0 and scale 2
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output,
            "1::INT, 1::INTEGER, 1::BIGINT, 1::SMALLINT, 1::TINYINT, 1::BYTEINT, " +
            "1::NUMBER(38,0), 1::DECIMAL(38,0), 1::NUMERIC(38,0), " +
            "1.50::NUMBER(10,2), 1.50::DECIMAL(10,2), 1.50::NUMERIC(10,2)",
            reader =>
            {
                // Then scale 0 is Int64 and scale 2 is Decimal with the column scale in the text
                for (var i = 0; i < 9; i++)
                {
                    Assert.Equal(typeof(long), reader.GetFieldType(i));
                    Assert.Equal(1L, reader.GetInt64(i));
                    Assert.Equal("1", reader.GetString(i));
                }

                for (var i = 9; i < 12; i++)
                {
                    Assert.Equal(typeof(decimal), reader.GetFieldType(i));
                    AssertScaledText(reader, i, "1.50", "1.5");
                }
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a NUMBER(38,0) value inside long is the same long through every numeric and text getter
    [SnowflakeFact]
    public async Task ScaleZeroValueInsideLongIsTheSameThroughEveryNumericAndTextGetterAsync()
    {
        var samples = ScaleZero.Where(sample => sample.FitsInt64).ToArray();

        // Given NUMBER(38,0) values from long.MinValue through long.MaxValue
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(samples), reader =>
        {
            // Then integer, decimal, text, and floating getters agree, and default mode returns true for a non-zero value and rejects char
            for (var i = 0; i < samples.Length; i++)
            {
                var sample = samples[i];
                var value = sample.AsLong ?? throw new InvalidOperationException();
                Assert.Equal(value, Assert.IsType<long>(reader.GetValue(i)));
                Assert.Equal(value, reader.GetFieldValue<long>(i));
                Assert.Equal(value, Assert.IsType<long>(reader.GetFieldValue<object>(i)));
                Assert.Equal(value, reader.GetInt64(i));
                Assert.Equal(value, reader.GetDecimal(i));
                Assert.Equal(sample.Literal, reader.GetString(i));
                AssertText(reader, i, sample.Literal);
                AssertDouble(sample.DoubleText, reader.GetDouble(i));
                AssertFloat(sample.FloatText, reader.GetFloat(i));
                AssertBoolean(reader, i, sample.BooleanValue, sample.AsLong is not 0L, arrowOverflow: false);
                AssertChar(reader, i, sample.FirstChar, arrowOverflow: false);
                if (sample.FitsByte)
                    Assert.Equal((byte)value, reader.GetByte(i));
                if (sample.FitsInt16)
                    Assert.Equal((short)value, reader.GetInt16(i));
                if (sample.FitsInt32)
                    Assert.Equal((int)value, reader.GetInt32(i));
            }

            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a NUMBER(38,0) value outside long and inside decimal is a decimal
    [SnowflakeFact]
    public async Task ScaleZeroValueBeyondLongReturnsDecimalAsync()
    {
        var samples = ScaleZero.Where(sample => sample.FitsDecimal && !sample.FitsInt64).ToArray();

        // Given NUMBER(38,0) values outside long that still fit in decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(samples), reader =>
        {
            // Then GetValue is that decimal, except on the old driver's JSON result which throws
            for (var i = 0; i < samples.Length; i++)
            {
                if (!BehaviorDifference.NewDriverOnly("BD#reader-fixed-beyond-int64-returns-decimal-on-json") && ResultFormatLane.IsJson)
                {
                    Assert.Throws<OverflowException>(() => reader.GetValue(i));
                    Assert.Throws<OverflowException>(() => reader.GetFieldValue<object>(i));
                }
                else
                {
                    var expected = decimal.Parse(samples[i].Literal, CultureInfo.InvariantCulture);
                    var value = Assert.IsType<decimal>(reader.GetValue(i));
                    Assert.Equal(expected, value);
                    Assert.Equal(value, reader.GetFieldValue<decimal>(i));
                    Assert.Equal(value, reader.GetFieldValue<object>(i));
                }

                Assert.Equal(samples[i].Literal, reader.GetString(i));
                AssertText(reader, i, samples[i].Literal);
                AssertDouble(samples[i].DoubleText, reader.GetDouble(i));
                AssertFloat(samples[i].FloatText, reader.GetFloat(i));
                Assert.Equal(decimal.Parse(samples[i].Literal, CultureInfo.InvariantCulture), reader.GetDecimal(i));
                AssertBoolean(reader, i, samples[i].BooleanValue, nonZero: true, arrowOverflow: false);
                AssertChar(reader, i, samples[i].FirstChar, arrowOverflow: false);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a NUMBER(38,0) value outside decimal is text and a floating value, and GetValue fails
    [SnowflakeFact]
    public async Task ScaleZeroValueBeyondDecimalIsTextAndFloatingPointAsync()
    {
        var samples = ScaleZero.Where(sample => !sample.FitsDecimal).ToArray();

        // Given NUMBER(38,0) values outside decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(samples), reader =>
        {
            // Then GetString keeps every digit and the floating getters follow the JSON digits
            for (var i = 0; i < samples.Length; i++)
            {
                Assert.Equal(samples[i].Literal, reader.GetString(i));
                if (!BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !ResultFormatLane.IsJson)
                    Assert.Throws<OverflowException>(() => reader.IsDBNull(i));
                else
                    Assert.False(reader.IsDBNull(i));

                if (!BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !ResultFormatLane.IsJson)
                {
                    Assert.Throws<OverflowException>(() =>
                    {
                        using var text = reader.GetTextReader(i);
                        _ = text.ReadToEnd();
                    });
                    Assert.Throws<OverflowException>(() => reader.GetBytes(i, 0, null, 0, 0));
                    Assert.Throws<OverflowException>(() => reader.GetChars(i, 0, null, 0, 0));
                    Assert.Throws<OverflowException>(() => reader.GetDouble(i));
                    Assert.Throws<OverflowException>(() => reader.GetFloat(i));
                }
                else
                {
                    AssertText(reader, i, samples[i].Literal);
                    AssertDouble(samples[i].DoubleText, reader.GetDouble(i));
                    AssertFloat(samples[i].FloatText, reader.GetFloat(i));
                }

                AssertBoolean(reader, i, samples[i].BooleanValue, nonZero: true, arrowOverflow: true);
                AssertChar(reader, i, samples[i].FirstChar, arrowOverflow: true);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: getters that cannot hold a NUMBER(38,0) value fail
    [SnowflakeFact]
    public async Task ScaleZeroOutOfRangeGettersFailAsync()
    {
        // Given NUMBER(38,0) values inside decimal and outside it
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(ScaleZero), reader =>
        {
            // Then a getter whose range does not hold the value throws, and so do GetValue and GetDecimal past decimal
            for (var i = 0; i < ScaleZero.Length; i++)
            {
                var sample = ScaleZero[i];
                if (!sample.FitsByte)
                    GetterMatrix.AssertFails(() => reader.GetByte(i), typeof(OverflowException), typeof(OverflowException));
                if (!sample.FitsInt16)
                    GetterMatrix.AssertFails(() => reader.GetInt16(i), typeof(OverflowException), typeof(OverflowException));
                if (!sample.FitsInt32)
                    GetterMatrix.AssertFails(() => reader.GetInt32(i), typeof(OverflowException), typeof(OverflowException));
                if (!sample.FitsInt64)
                    GetterMatrix.AssertFails(() => reader.GetInt64(i), typeof(OverflowException), typeof(OverflowException));
                if (!sample.FitsDecimal)
                {
                    GetterMatrix.AssertFails(() => reader.GetDecimal(i), typeof(OverflowException), typeof(OverflowException));
                    GetterMatrix.AssertFails(() => reader.GetValue(i), typeof(OverflowException), typeof(OverflowException));
                }
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: GetGuid, GetDateTime, and GetTimeSpan do not read a NUMBER
    [SnowflakeFact]
    public async Task ScaleZeroUnsupportedGettersFailAsync()
    {
        // Given a NUMBER(38,0) value inside long and one outside decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "1::NUMBER(38,0), 1000000000000000000000000000000::NUMBER(38,0)", reader =>
        {
            // Then GetGuid fails as a format error, and GetDateTime and GetTimeSpan fail as a conversion
            for (var i = 0; i < 2; i++)
                GetterMatrix.AssertFails(() => reader.GetGuid(i), typeof(FormatException), typeof(FormatException));

            AssertDateTime(reader, 0, arrowOverflow: false);
            AssertDateTime(reader, 1, arrowOverflow: true);
            AssertTimeSpan(reader, 0, arrowOverflow: false);
            AssertTimeSpan(reader, 1, arrowOverflow: true);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: GetArray, GetMap, and GetObject do not read a NUMBER
    [SnowflakeFact]
    public async Task StructuredGettersOnANumberFailAsync()
    {
        // Given a NUMBER(38,0) value
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "1::NUMBER(38,0)", reader =>
        {
            // Then each structured getter fails as a conversion
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, "GetArray", 0), StructuredTypeError);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, "GetMap", 0), StructuredTypeError);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, "GetObject", 0), StructuredTypeError);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a NULL NUMBER(38,0) is DBNull and GetString returns null
    [SnowflakeFact]
    public async Task ScaleZeroNullGetStringReturnsNullAsync()
    {
        // Given a NULL NUMBER(38,0)
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::NUMBER(38,0)", reader =>
        {
            // Then IsDBNull is true, GetValue is DBNull, and GetString and GetTextReader are empty
            AssertNullCommon(reader, 0);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: typed getters on a NULL NUMBER(38,0) or NUMBER(10,2) fail
    [SnowflakeFact]
    public async Task NullTypedGettersFailAtScaleZeroAndScaleTwoAsync()
    {
        // Given a NULL NUMBER(38,0) and a NULL NUMBER(10,2)
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::NUMBER(38,0), NULL::NUMBER(10,2)", reader =>
        {
            // Then each typed getter throws the old cast failure
            for (var i = 0; i < 2; i++)
            {
                GetterMatrix.AssertFails(() => reader.GetBoolean(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetByte(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt16(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt32(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt64(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDecimal(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDouble(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetFloat(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDateTime(i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => ReadTimeSpan(reader, i), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetGuid(i), typeof(InvalidCastException), typeof(ArgumentNullException));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: GetChar, GetBytes, and GetChars on a NULL NUMBER(38,0) or NUMBER(10,2) fail on the new driver
    [SnowflakeFact]
    public async Task NullCopyGettersFailAtScaleZeroAndScaleTwoAsync()
    {
        // Given a NULL NUMBER(38,0) and a NULL NUMBER(10,2)
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::NUMBER(38,0), NULL::NUMBER(10,2)", reader =>
        {
            // Then copy getters throw on the new driver, and the old lanes keep their own results
            for (var i = 0; i < 2; i++)
                AssertNullCopies(reader, i);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: NUMBER(10,2) text and decimal keep the column scale
    [SnowflakeFact]
    public async Task PositiveScaleTextAndDecimalKeepTheColumnScaleAsync()
    {
        // Given NUMBER(10,2) values, including trailing zeros
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(ScaleTwo), reader =>
        {
            // Then the text and the decimal scale are the column scale
            for (var i = 0; i < ScaleTwo.Length; i++)
            {
                var sample = ScaleTwo[i];
                AssertScaledText(reader, i, sample.Literal, sample.ArrowText);
                var value = reader.GetDecimal(i);
                Assert.Equal(decimal.Parse(sample.Literal, CultureInfo.InvariantCulture), value);
                Assert.Equal(value, Assert.IsType<decimal>(reader.GetValue(i)));
                if (!(BehaviorDifference.NewDriverOnly("BD#fixed-scale-kept-in-text") && !OldConversionsFlag.IsEnabled) && !ResultFormatLane.IsJson)
                    Assert.Equal(sample.ArrowScale, DecimalScale(value));
                else
                    Assert.Equal(ColumnScale, DecimalScale(value));

                AssertDouble(sample.DoubleText, reader.GetDouble(i));
                AssertFloat(sample.DoubleText, reader.GetFloat(i));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: integer getters on NUMBER(10,2) accept an exact integer and reject a fraction
    [SnowflakeFact]
    public async Task PositiveScaleIntegerGettersRequireAnExactIntegerAsync()
    {
        // Given NUMBER(10,2) values, including 2.00 and 0.00
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(ScaleTwo), reader =>
        {
            // Then default mode returns the integer only when it is exact
            for (var i = 0; i < ScaleTwo.Length; i++)
                AssertInteger(reader, i, ScaleTwo[i]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: GetByte of -2.50 fails after truncation
    [SnowflakeFact]
    public async Task PositiveScaleGetByteOfNegativeTwoAndAHalfFailsAsync()
    {
        // Given NUMBER(10,2) value -2.50
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "-2.50::NUMBER(10,2)", reader =>
        {
            // Then GetByte throws: the old JSON result cannot parse it, and truncation leaves -2
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(OverflowException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: GetBoolean on NUMBER(10,2) is true for a non-zero value and GetChar fails
    [SnowflakeFact]
    public async Task PositiveScaleBooleanIsNonZeroAndCharIsRejectedAsync()
    {
        // Given NUMBER(10,2) values
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SqlOf(ScaleTwo), reader =>
        {
            // Then default mode returns true for a non-zero value and rejects char; old JSON follows the first character and old Arrow rejects both
            for (var i = 0; i < ScaleTwo.Length; i++)
            {
                AssertBoolean(reader, i, ScaleTwo[i].BooleanValue, ScaleTwo[i].NonZero, arrowOverflow: false);
                AssertChar(reader, i, ScaleTwo[i].FirstChar, arrowOverflow: false);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: old Arrow text follows the current culture and every other text stays invariant
    [SnowflakeFact]
    public async Task ScaledTextFollowsTheCultureOnlyInOldArrowAsync()
    {
        // Given 1.5 at scale 2 and the de-DE culture
        // When GetString reads it
        await OnRowInCultureAsync("de-DE", "1.50::NUMBER(10,2)", reader =>
        {
            // Then old Arrow returns "1,5" and every other mode returns "1.50"
            AssertScaledText(reader, 0, "1.50", "1,5");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a scale above 28 rounds the decimal to 28 places and the text keeps the column scale
    [SnowflakeFact]
    public async Task ScaleAboveTwentyEightRoundsDecimalAndKeepsTextAsync()
    {
        // Given 0.5 at scale 30 and 1 at scale 37
        // When the row is read
        await GetterMatrix.OnRowAsync(
            _fixture,
            _output,
            "0.5::NUMBER(38,30), 1::NUMBER(38,37)",
            reader =>
            {
                // Then the text keeps the column scale, the decimal is rounded half to even to 28 places, and old Arrow returns the Apache Arrow decimal
                var half = "0.5" + new string('0', 29);
                var halfArrow = ArrowDecimal(half, 30);
                AssertScaledText(reader, 0, half, halfArrow.ToString(CultureInfo.InvariantCulture));
                AssertRoundedDecimal(reader, 0, 0.5m, halfArrow, jsonThrows: false);
                AssertDouble("0.5", reader.GetDouble(0));

                var one = "1." + new string('0', 37);
                var oneArrow = ArrowDecimal(one, 37);
                AssertScaledText(reader, 1, one, oneArrow.ToString(CultureInfo.InvariantCulture));
                AssertRoundedDecimal(reader, 1, 1m, oneArrow, jsonThrows: true);
                AssertDouble("1", reader.GetDouble(1));
            },
            TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: 10^-28 parses as 1E-28, and old Arrow casts the decimal it built
    [SnowflakeFact]
    public async Task ScaleTwentyEightDoubleReadsTheFullTextAsync()
    {
        var text = "0." + new string('0', 27) + "1";
        var decimalCast = (double)decimal.Parse(text, CultureInfo.InvariantCulture);

        // Given 10^-28 as NUMBER(38,28)
        // When the row is read
        await GetterMatrix.OnRowAsync(_fixture, _output, text + "::NUMBER(38,28)", reader =>
        {
            // Then the text has 28 places, default mode parses that text, and old Arrow matches this runtime's decimal cast
            Assert.Equal(text, reader.GetString(0));
            var expected = !(BehaviorDifference.NewDriverOnly("BD#fixed-double-reads-the-full-text") && !OldConversionsFlag.IsEnabled)
                && !ResultFormatLane.IsJson
                    ? decimalCast
                    : 1E-28;
            Assert.Equal(expected, reader.GetDouble(0));
            AssertFloat("1E-28", reader.GetFloat(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a scale above 28 rounds half to even, old Arrow returns the Apache Arrow decimal, and old JSON rejects a row
    [SnowflakeFact]
    public async Task ScaleAboveTwentyEightRoundsTheExtraDigitHalfToEvenAsync()
    {
        var full = "0.5" + new string('0', 27) + "6";
        var tiny = "0." + new string('0', 27) + "25";
        var roundedUp = decimal.Parse("0.5" + new string('0', 26) + "1", CultureInfo.InvariantCulture);
        var arrowValue = ArrowDecimal(full, 29);
        var tinyRounded = decimal.Parse("0." + new string('0', 27) + "2", CultureInfo.InvariantCulture);

        // Given 0.5+6e-29 at scale 29, and 2.5e-28 at scale 29
        // When the row is read
        await GetterMatrix.OnRowAsync(
            _fixture,
            _output,
            full + "::NUMBER(38,29), " + tiny + "::NUMBER(38,29)",
            reader =>
            {
                // Then the new driver rounds half to even where the old driver's Arrow result returns the Apache Arrow decimal or throws
                var standard = BehaviorDifference.NewDriverOnly("BD#fixed-get-decimal-nearest") && !OldConversionsFlag.IsEnabled;
                var newDriver = BehaviorDifference.NewDriverOnly("BD#fixed-get-decimal-nearest");
                if (standard || ResultFormatLane.IsJson)
                    Assert.Equal(full, reader.GetString(0));
                else
                    Assert.Equal(arrowValue.ToString(CultureInfo.InvariantCulture), reader.GetString(0));

                if (!standard && !ResultFormatLane.IsJson)
                    Assert.Equal(arrowValue, reader.GetDecimal(0));
                else
                {
                    Assert.Equal(roundedUp, reader.GetDecimal(0));
                    Assert.Equal(28, DecimalScale(reader.GetDecimal(0)));
                }

                if (newDriver || ResultFormatLane.IsJson)
                {
                    Assert.Equal(tiny, reader.GetString(1));
                    AssertDouble("2.5E-28", reader.GetDouble(1));
                }
                else
                {
                    Assert.Throws<InvalidCastException>(() => reader.GetString(1));
                    Assert.Throws<OverflowException>(() => reader.GetDouble(1));
                }

                if (newDriver)
                {
                    Assert.Equal(tinyRounded, reader.GetDecimal(1));
                    Assert.Equal(28, DecimalScale(reader.GetDecimal(1)));
                }
                else if (ResultFormatLane.IsJson)
                    Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetDecimal(1));
                else
                    Assert.Throws<OverflowException>(() => reader.GetDecimal(1));
            },
            TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: a scale-9 value outside decimal is text and a double, and the decimal getters fail
    [SnowflakeFact]
    public async Task ScaleNineValueOutsideDecimalIsTextAndDoubleAsync()
    {
        var text = new string('9', 29) + ".000000000";

        // Given a NUMBER(38,9) value outside decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(
            _fixture,
            _output,
            "99999999999999999999999999999::NUMBER(38,9)",
            reader =>
            {
                // Then the text keeps the scale, and the double follows the JSON digits
                Assert.Equal(text, reader.GetString(0));
                if (!BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !ResultFormatLane.IsJson)
                {
                    Assert.Throws<OverflowException>(() =>
                    {
                        using var ignored = reader.GetTextReader(0);
                        _ = ignored.ReadToEnd();
                    });
                    Assert.Throws<OverflowException>(() => reader.GetBytes(0, 0, null, 0, 0));
                    Assert.Throws<OverflowException>(() => reader.GetChars(0, 0, null, 0, 0));
                    Assert.Throws<OverflowException>(() => reader.GetDouble(0));
                }
                else
                {
                    AssertText(reader, 0, text);
                    AssertDouble("1E+29", reader.GetDouble(0));
                }
            },
            TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: decimal getters fail for a scale-9 value outside decimal
    [SnowflakeFact]
    public async Task ScaleNineValueOutsideDecimalGettersFailAsync()
    {
        // Given a NUMBER(38,9) value outside decimal
        // When the row is read
        await GetterMatrix.OnRowAsync(
            _fixture,
            _output,
            "99999999999999999999999999999::NUMBER(38,9)",
            reader =>
            {
                // Then GetDecimal and GetValue throw on both old result formats
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(OverflowException), typeof(OverflowException));
                GetterMatrix.AssertFails(() => reader.GetValue(0), typeof(OverflowException), typeof(OverflowException));
            },
            TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private static void AssertSchemaRow(DataRow row, string name, Type dataType, int precision, int scale)
    {
        Assert.Equal(name, row[SchemaTableColumn.ColumnName]);
        Assert.Equal(dataType, row[SchemaTableColumn.DataType]);
        Assert.Equal(SFDataType.FIXED, (SFDataType)row[SchemaTableColumn.ProviderType]);
        Assert.Equal(precision, row[SchemaTableColumn.NumericPrecision]);
        Assert.Equal(scale, row[SchemaTableColumn.NumericScale]);
    }

    private static void AssertRoundedDecimal(DbDataReader reader, int ordinal, decimal expected, decimal arrowValue, bool jsonThrows)
    {
        if (jsonThrows
            && !BehaviorDifference.NewDriverOnly("BD#fixed-get-decimal-nearest")
            && ResultFormatLane.IsJson)
        {
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetDecimal(ordinal));
            Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetValue(ordinal));
            return;
        }

        var value = reader.GetDecimal(ordinal);
        if (!(BehaviorDifference.NewDriverOnly("BD#fixed-get-decimal-nearest") && !OldConversionsFlag.IsEnabled) && !ResultFormatLane.IsJson)
        {
            Assert.Equal(arrowValue, value);
            Assert.Equal(DecimalScale(arrowValue), DecimalScale(value));
        }
        else
        {
            Assert.Equal(expected, value);
            Assert.Equal(28, DecimalScale(value));
        }

        Assert.Equal(value, Assert.IsType<decimal>(reader.GetValue(ordinal)));
    }

    private static void AssertNullCommon(DbDataReader reader, int ordinal)
    {
        Assert.True(reader.IsDBNull(ordinal));
        Assert.Same(DBNull.Value, reader.GetValue(ordinal));
        Assert.Same(DBNull.Value, reader.GetFieldValue<object>(ordinal));
        Assert.Null(reader.GetString(ordinal));
        using var text = reader.GetTextReader(ordinal);
        Assert.Equal(string.Empty, text.ReadToEnd());
    }

    private static void AssertNullCopies(DbDataReader reader, int ordinal)
    {
        if (!BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw"))
        {
            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<NullReferenceException>(() => reader.GetChar(ordinal));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(ordinal, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(ordinal, 0, null, 0, 0));
                return;
            }

            Assert.Throws<InvalidCastException>(() => reader.GetChar(ordinal));
            Assert.Equal(0L, reader.GetBytes(ordinal, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(ordinal, 0, null, 0, 0));
            return;
        }

        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(ordinal)).ErrorCode);
        if (OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson)
        {
            Assert.Equal(0L, reader.GetBytes(ordinal, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(ordinal, 0, null, 0, 0));
            return;
        }

        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBytes(ordinal, 0, null, 0, 0)).ErrorCode);
        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChars(ordinal, 0, null, 0, 0)).ErrorCode);
    }

    private async Task OnRowInCultureAsync(string culture, string sql, Action<DbDataReader> assert, CancellationToken cancellationToken)
    {
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo(culture);
        try
        {
            await GetterMatrix.OnRowAsync(_fixture, _output, sql, assert, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    private static void AssertScaledText(DbDataReader reader, int ordinal, string kept, string arrow)
    {
        var expected = !(BehaviorDifference.NewDriverOnly("BD#fixed-scale-kept-in-text") && !OldConversionsFlag.IsEnabled) && !ResultFormatLane.IsJson
            ? arrow
            : kept;
        Assert.Equal(expected, reader.GetString(ordinal));
        AssertText(reader, ordinal, expected);
    }

    private static void AssertText(DbDataReader reader, int ordinal, string expected)
    {
        using var text = reader.GetTextReader(ordinal);
        Assert.Equal(expected, text.ReadToEnd());
        GetterMatrix.AssertBytes(reader, ordinal, Encoding.UTF8.GetBytes(expected));
        GetterMatrix.AssertChars(reader, ordinal, expected);
    }

    private static void AssertBoolean(DbDataReader reader, int ordinal, bool jsonValue, bool nonZero, bool arrowOverflow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#fixed-get-boolean-nonzero") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
        {
            Assert.Equal(nonZero, reader.GetBoolean(ordinal));
            return;
        }

        if (!ResultFormatLane.IsJson)
        {
            if (arrowOverflow)
                Assert.Throws<OverflowException>(() => reader.GetBoolean(ordinal));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(ordinal));
            return;
        }

        Assert.Equal(jsonValue, reader.GetBoolean(ordinal));
    }

    private static void AssertChar(DbDataReader reader, int ordinal, char expected, bool arrowOverflow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#fixed-get-char-throws") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(ordinal)).ErrorCode);
            return;
        }

        if (!ResultFormatLane.IsJson)
        {
            if (arrowOverflow)
                Assert.Throws<OverflowException>(() => reader.GetChar(ordinal));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetChar(ordinal));
            return;
        }

        Assert.Equal(expected, reader.GetChar(ordinal));
    }

    private static void AssertDateTime(DbDataReader reader, int ordinal, bool arrowOverflow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetDateTime(ordinal)).ErrorCode);
            return;
        }

        if (!ResultFormatLane.IsJson && arrowOverflow)
            Assert.Throws<OverflowException>(() => reader.GetDateTime(ordinal));
        else if (!ResultFormatLane.IsJson)
            Assert.Throws<InvalidCastException>(() => reader.GetDateTime(ordinal));
        else
            GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(ordinal), InvalidDataConversion);
    }

    private static void AssertTimeSpan(DbDataReader reader, int ordinal, bool arrowOverflow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => ReadTimeSpan(reader, ordinal)).ErrorCode);
            return;
        }

        if (!ResultFormatLane.IsJson && arrowOverflow)
            Assert.Throws<OverflowException>(() => ReadTimeSpan(reader, ordinal));
        else
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader, ordinal), InvalidDataConversion);
    }

    private static void AssertInteger(DbDataReader reader, int ordinal, ScaledSample sample)
    {
        var newDriver = BehaviorDifference.NewDriverOnly("BD#fixed-integer-getters-exact-or-fail");
        var truncates = !ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled);
        if (newDriver && !truncates)
        {
            if (sample.Exact is long exact)
            {
                Assert.Equal(exact, reader.GetInt64(ordinal));
                Assert.Equal((int)exact, reader.GetInt32(ordinal));
                Assert.Equal((short)exact, reader.GetInt16(ordinal));
                Assert.Equal((byte)exact, reader.GetByte(ordinal));
                return;
            }

            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt64(ordinal)).ErrorCode);
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt32(ordinal)).ErrorCode);
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt16(ordinal)).ErrorCode);
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetByte(ordinal)).ErrorCode);
            return;
        }

        if (!truncates)
        {
            Assert.Throws<FormatException>(() => reader.GetInt64(ordinal));
            Assert.Throws<FormatException>(() => reader.GetInt32(ordinal));
            Assert.Throws<FormatException>(() => reader.GetInt16(ordinal));
            Assert.Throws<FormatException>(() => reader.GetByte(ordinal));
            return;
        }

        Assert.Equal(sample.Truncated, reader.GetInt64(ordinal));
        Assert.Equal((int)sample.Truncated, reader.GetInt32(ordinal));
        Assert.Equal((short)sample.Truncated, reader.GetInt16(ordinal));
        if (sample.Truncated is >= byte.MinValue and <= byte.MaxValue)
            Assert.Equal((byte)sample.Truncated, reader.GetByte(ordinal));
        else if (newDriver)
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetByte(ordinal)).ErrorCode);
        else
            Assert.Throws<OverflowException>(() => reader.GetByte(ordinal));
    }

    private static void ReadTimeSpan(DbDataReader reader, int ordinal)
    {
        var method = reader.GetType().GetMethod("GetTimeSpan");
        Assert.NotNull(method);
        Invoke(method, reader, ordinal);
    }

    private static void ReadStructured(DbDataReader reader, string name, int ordinal)
    {
        var method = reader.GetType().GetMethods().Single(candidate =>
            candidate.Name == name && candidate.IsGenericMethodDefinition && candidate.GetParameters().Length == 1);
        var closed = name switch
        {
            "GetMap" => method.MakeGenericMethod(typeof(string), typeof(int)),
            "GetObject" => method.MakeGenericMethod(typeof(StructuredRow)),
            _ => method.MakeGenericMethod(typeof(string)),
        };
        Invoke(closed, reader, ordinal);
    }

    private static void Invoke(MethodInfo method, DbDataReader reader, int ordinal)
    {
        try
        {
            method.Invoke(reader, [ordinal]);
        }
        catch (TargetInvocationException ex) when (ex.InnerException is not null)
        {
            ExceptionDispatchInfo.Capture(ex.InnerException).Throw();
        }
    }

    private static string SqlOf(IReadOnlyList<IntegerSample> samples) =>
        string.Join(", ", samples.Select(sample => sample.Sql));

    private static string SqlOf(IReadOnlyList<ScaledSample> samples) =>
        string.Join(", ", samples.Select(sample => sample.Sql));

    private static void AssertDouble(string expected, double actual) =>
        Assert.Equal(double.Parse(expected, CultureInfo.InvariantCulture), actual);

    private static void AssertFloat(string expected, float actual) =>
        Assert.Equal(float.Parse(expected, CultureInfo.InvariantCulture), actual);

    private static decimal ArrowDecimal(string digits, int scale)
    {
        var coefficient = BigInteger.Parse(digits.Replace(".", string.Empty), CultureInfo.InvariantCulture);
        var raw = coefficient.ToByteArray();
        var sign = coefficient.Sign < 0 ? (byte)0xFF : (byte)0x00;
        var bytes = new byte[16];
        for (var b = 0; b < bytes.Length; b++)
            bytes[b] = b < raw.Length ? raw[b] : sign;

        var data = new ArrayData(new Decimal128Type(38, scale), 1, 0, 0, [ArrowBuffer.Empty, new ArrowBuffer(bytes)]);
        return new Decimal128Array(data).GetValue(0) ?? throw new InvalidOperationException("Apache Arrow returned no decimal.");
    }

    private static int DecimalScale(decimal value) => (decimal.GetBits(value)[3] >> 16) & 0xFF;

    private sealed class IntegerSample
    {
        public IntegerSample(
            string literal,
            long? asLong,
            bool fitsDecimal,
            bool booleanValue,
            char firstChar,
            string doubleText,
            string floatText)
        {
            Literal = literal;
            AsLong = asLong;
            FitsDecimal = fitsDecimal;
            BooleanValue = booleanValue;
            FirstChar = firstChar;
            DoubleText = doubleText;
            FloatText = floatText;
        }

        public string Literal { get; }

        public long? AsLong { get; }

        public bool FitsDecimal { get; }

        public bool BooleanValue { get; }

        public char FirstChar { get; }

        public string DoubleText { get; }

        public string FloatText { get; }

        public string Sql => Literal + "::NUMBER(38,0)";

        public bool FitsInt64 => AsLong is not null;

        public bool FitsInt32 => AsLong is >= int.MinValue and <= int.MaxValue;

        public bool FitsInt16 => AsLong is >= short.MinValue and <= short.MaxValue;

        public bool FitsByte => AsLong is >= byte.MinValue and <= byte.MaxValue;
    }

    private sealed class ScaledSample
    {
        public ScaledSample(
            string literal,
            string arrowText,
            long truncated,
            long? exact,
            bool nonZero,
            bool booleanValue,
            char firstChar,
            string doubleText,
            int arrowScale)
        {
            Literal = literal;
            ArrowText = arrowText;
            Truncated = truncated;
            Exact = exact;
            NonZero = nonZero;
            BooleanValue = booleanValue;
            FirstChar = firstChar;
            DoubleText = doubleText;
            ArrowScale = arrowScale;
        }

        public string Literal { get; }

        public string ArrowText { get; }

        public long Truncated { get; }

        public long? Exact { get; }

        public bool NonZero { get; }

        public bool BooleanValue { get; }

        public char FirstChar { get; }

        public string DoubleText { get; }

        public int ArrowScale { get; }

        public string Sql => Literal + "::NUMBER(10,2)";
    }

    private sealed class StructuredRow
    {
        public int Id { get; set; }
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FixedGetterMatrixTest : FixedGetterMatrixTestBase
{
    public FixedGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FixedGetterMatrixOldConversionsTest : FixedGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public FixedGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
