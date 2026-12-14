extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using TimeZoneConverter;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class TimestampLtzGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected TimestampLtzGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    /// <summary>The previous driver's Arrow conversion: the old driver, or the new driver with the flag on, reading an Arrow result.</summary>
    private static bool OldArrowConversions => !ResultFormatLane.IsJson && OldConversions;

    /// <summary>The previous driver's JSON conversion: the old driver, or the new driver with the flag on, reading a JSON result.</summary>
    private static bool OldJsonConversions => ResultFormatLane.IsJson && OldConversions;

    private static bool OldConversions =>
        !BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") || OldConversionsFlag.IsEnabled;

    public static TheoryData<string, string, string> Timestamps() => new()
    {
        { "'1970-01-01 00:00:00 +00:00'::TIMESTAMP_LTZ(0)", "1970-01-01 00:00:00 +00:00", "0" },
        { "'1969-12-31 23:59:59 +00:00'::TIMESTAMP_LTZ(0)", "1969-12-31 23:59:59 +00:00", "-1" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", "2024-01-15 10:30:00 +00:00", "1705314600" },
        { "'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", "2024-01-15 10:30:00.123 +00:00", "1705314600.123" },
        { "'2024-07-15 10:30:00.123456 +00:00'::TIMESTAMP_LTZ(6)", "2024-07-15 10:30:00.123456 +00:00", "1721039400.123456" },
        { "'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)", "2024-01-15 10:30:00.1234567 +00:00", "1705314600.123456789" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ", "2024-01-15 10:30:00 +00:00", "1705314600.000000000" },
    };

    public static TheoryData<string, string, string, string> Texts() => new()
    {
        { "'1970-01-01 00:00:00 +00:00'::TIMESTAMP_LTZ(0)", "1970-01-01 00:00:00 +00:00", "", "0" },
        { "'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", "2024-01-15 10:30:00.123 +00:00", ".123", "1705314600.123" },
        { "'2024-07-15 10:30:00.1 +00:00'::TIMESTAMP_LTZ(3)", "2024-07-15 10:30:00.1 +00:00", ".100", "1721039400.100" },
        { "'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)", "2024-01-15 10:30:00.1234567 +00:00", ".123456789", "1705314600.123456789" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ", "2024-01-15 10:30:00 +00:00", ".000000000", "1705314600.000000000" },
        { "'1969-12-31 23:59:59.5 +00:00'::TIMESTAMP_LTZ(1)", "1969-12-31 23:59:59.5 +00:00", ".5", "-0.5" },
    };

    public static TheoryData<string, string, string> SessionTimestamps() => new()
    {
        { "Asia/Kathmandu", "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", "2024-01-15 16:15:00 +05:45" },
        { "America/Los_Angeles", "'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", "2024-01-15 02:30:00.123 -08:00" },
        { "America/Los_Angeles", "'2024-07-15 10:30:00.123456 +00:00'::TIMESTAMP_LTZ(6)", "2024-07-15 03:30:00.123456 -07:00" },
        { "Pacific/Kiritimati", "'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)", "2024-01-16 00:30:00.1234567 +14:00" },
    };

    // Given a TIMESTAMP_LTZ(3) column named T
    // When its metadata is read
    // Then the field type is DateTimeOffset and the Snowflake type name is TIMESTAMP_LTZ
    [SnowflakeFact]
    public async Task MetadataIsTimestampLtzAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3) AS T", reader =>
        {
            Assert.Equal(typeof(DateTimeOffset), reader.GetFieldType(0));
            Assert.Equal("TIMESTAMP_LTZ", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("T", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(DateTimeOffset), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.TIMESTAMP_LTZ, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection that does not honor the session time zone
    // When GetValue and GetFieldValue<DateTimeOffset> read it
    // Then the value is the instant at the machine's local offset for it, truncated to 100 ns
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task GetValueIsTheInstantInTheLocalTimeZoneAsync(string sql, string utc, string jsonSeconds)
    {
        _ = jsonSeconds;
        var expected = InTimeZone(utc, TimeZoneInfo.Local);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(expected.Offset, value.Offset);
            Assert.Equal(expected.Offset, reader.GetFieldValue<DateTimeOffset>(0).Offset);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection that does not honor the session time zone
    // When GetDateTime reads it
    // Then the value is the local wall-clock date and time with an unspecified kind
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task GetDateTimeIsTheLocalWallClockAsync(string sql, string utc, string jsonSeconds)
    {
        _ = jsonSeconds;
        var expected = InTimeZone(utc, TimeZoneInfo.Local).DateTime;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = reader.GetDateTime(0);
            Assert.Equal(expected, value);
            Assert.Equal(DateTimeKind.Unspecified, value.Kind);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection with HonorSessionTimezone=true and a session TIMEZONE
    // When GetValue reads it
    // Then the value is the instant at the session time zone's offset for it, minutes included
    [SnowflakeTheory]
    [MemberData(nameof(SessionTimestamps))]
    public async Task GetValueIsTheInstantInTheSessionTimeZoneAsync(string timeZone, string sql, string dateTimeOffset)
    {
        var expected = ParseDateTimeOffset(dateTimeOffset);
        await OnRowInSessionTimeZoneAsync(timeZone, sql, reader =>
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(expected.Offset, value.Offset);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection with HonorSessionTimezone=true and a session TIMEZONE
    // When GetDateTime reads it
    // Then the value is the wall clock in the session time zone with an unspecified kind, and legacy JSON marks it local
    [SnowflakeTheory]
    [MemberData(nameof(SessionTimestamps))]
    public async Task GetDateTimeIsTheWallClockInTheSessionTimeZoneAsync(string timeZone, string sql, string dateTimeOffset)
    {
        var expected = ParseDateTimeOffset(dateTimeOffset).DateTime;
        var expectedKind = ExpectedSessionKind(TZConvert.GetTimeZoneInfo(timeZone));
        await OnRowInSessionTimeZoneAsync(timeZone, sql, reader =>
        {
            var value = reader.GetDateTime(0);
            Assert.Equal(expected, value);
            Assert.Equal(expectedKind, value.Kind);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value in the hour that repeats when America/Los_Angeles goes back from daylight saving time
    // And a connection with HonorSessionTimezone=true and the session TIMEZONE America/Los_Angeles
    // When GetValue reads it
    // Then the value has the daylight saving offset of the instant, and the old driver takes the standard offset of the wall clock
    [SnowflakeFact]
    public async Task GetValueInTheRepeatedHourKeepsTheInstantAsync()
    {
        var expected = BehaviorDifference.NewDriverOnly("BD#timestamp-ltz-repeated-hour-uses-the-instant-offset")
            ? ParseDateTimeOffset("2024-11-03 01:30:00 -07:00")
            : ParseDateTimeOffset("2024-11-03 01:30:00 -08:00");
        await OnRowInSessionTimeZoneAsync("America/Los_Angeles", "'2024-11-03 08:30:00 +00:00'::TIMESTAMP_LTZ(0)", reader =>
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(expected.Offset, value.Offset);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection with HonorSessionTimezone=true and a session TIMEZONE
    // And the de-DE culture
    // When GetString reads it
    // Then the text is the DateTimeOffset in the session time zone in the invariant culture with the scale's fractional digits, the previous driver's JSON text is the seconds, and its Arrow text is the de-DE DateTimeOffset
    [SnowflakeFact]
    public async Task GetStringIsInTheSessionTimeZoneAsync()
    {
        var value = new DateTimeOffset(2024, 1, 15, 16, 15, 0, 123, new TimeSpan(5, 45, 0));
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            await OnRowInSessionTimeZoneAsync("Asia/Kathmandu", "'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", reader =>
            {
                Assert.Equal(ExpectedText("01/15/2024 16:15:00.123 +05:45", value, "1705314600.123"), reader.GetString(0));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    // Given a TIMESTAMP_LTZ value
    // When GetTimeSpan reads it
    // Then both drivers throw error 270003
    [SnowflakeFact]
    public async Task GetTimeSpanFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetDecimal, GetDouble and GetFloat read it
    // Then the value is the seconds since the Unix epoch, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task FloatingPointAndDecimalAreTheSecondsSinceTheEpochAsync(string sql, string utc, string jsonSeconds)
    {
        _ = utc;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
            {
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
            else
            {
                Assert.Equal(decimal.Parse(jsonSeconds, CultureInfo.InvariantCulture), reader.GetDecimal(0));
                Assert.Equal(double.Parse(jsonSeconds, CultureInfo.InvariantCulture), reader.GetDouble(0));
                Assert.Equal(float.Parse(jsonSeconds, CultureInfo.InvariantCulture), reader.GetFloat(0));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ(0) value
    // When the integer getters read it
    // Then the value is the whole seconds since the epoch when it fits, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:00 +00:00'::TIMESTAMP_LTZ(0)", 0L)]
    [InlineData("'1970-01-01 00:04:15 +00:00'::TIMESTAMP_LTZ(0)", 255L)]
    [InlineData("'1969-12-31 23:59:59 +00:00'::TIMESTAMP_LTZ(0)", -1L)]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", 1_705_314_600L)]
    public async Task IntegersAreTheWholeSecondsAtScaleZeroAsync(string sql, long seconds)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
            {
                GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
                return;
            }

            Assert.Equal(seconds, reader.GetInt64(0));
            Assert.Equal((int)seconds, reader.GetInt32(0));
            if (seconds is >= short.MinValue and <= short.MaxValue)
                Assert.Equal((short)seconds, reader.GetInt16(0));
            else
                GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(InvalidCastException));

            if (seconds is >= byte.MinValue and <= byte.MaxValue)
                Assert.Equal((byte)seconds, reader.GetByte(0));
            else
                GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value with ten or more digits of whole seconds and a scale with fractional digits
    // When the integer getters read it
    // Then the read fails, and legacy JSON overflows every type narrower than long before reaching the decimal point
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(3)")]
    [InlineData("'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)")]
    public async Task IntegersFailWhenTheScaleHasFractionalDigitsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value with few digits of whole seconds and a scale with fractional digits
    // When the integer getters read it
    // Then the read fails, and legacy JSON throws FormatException at the decimal point
    [SnowflakeFact]
    public async Task IntegersFailAtTheDecimalPointForShortSecondsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'1970-01-01 00:00:12.5 +00:00'::TIMESTAMP_LTZ(1)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetBoolean reads it
    // Then it is true when the seconds since the epoch start with 1, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01 +00:00'::TIMESTAMP_LTZ(0)", true)]
    [InlineData("'1970-01-01 00:00:00 +00:00'::TIMESTAMP_LTZ(0)", false)]
    [InlineData("'1969-12-31 23:59:59 +00:00'::TIMESTAMP_LTZ(0)", false)]
    [InlineData("'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", true)]
    public async Task GetBooleanReadsTheFirstCharacterOfTheSecondsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            else
                Assert.Equal(expected, reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetChar reads it
    // Then the previous driver's JSON conversion returns the first character of GetString, and every other read fails
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01 +00:00'::TIMESTAMP_LTZ(0)", '1')]
    [InlineData("'1970-01-01 00:00:00 +00:00'::TIMESTAMP_LTZ(0)", '0')]
    [InlineData("'1969-12-31 23:59:59 +00:00'::TIMESTAMP_LTZ(0)", '-')]
    [InlineData("'2024-01-15 10:30:00.123 +00:00'::TIMESTAMP_LTZ(3)", '1')]
    public async Task GetCharIsTheFirstCharacterOfTheOldJsonTextAsync(string sql, char oldJsonChar)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldJsonConversions)
            {
                Assert.Equal(oldJsonChar, reader.GetChar(0));
                Assert.Equal(reader.GetString(0)[0], reader.GetChar(0));
            }
            else
            {
                GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value on a connection that does not honor the session time zone, and the de-DE culture
    // When GetString and GetTextReader read it
    // Then the text is the local DateTimeOffset in the invariant culture with the scale's fractional digits, the previous driver's JSON text is the seconds, and its Arrow text is the de-DE DateTimeOffset
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetStringIsTheInvariantDateTimeOffsetAsync(string sql, string utc, string fraction, string jsonSeconds)
    {
        var text = ExpectedLocalText(utc, fraction, jsonSeconds);
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            Assert.Equal(text, reader.GetString(0));
            Assert.Equal(text, reader.GetTextReader(0).ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value and the de-DE culture
    // When GetBytes and GetStream read it
    // Then the bytes are the GetString text in UTF-8, and in ASCII for the previous driver's Arrow conversion
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", "2024-01-15 10:30:00 +00:00", "", "1705314600")]
    [InlineData("'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)", "2024-01-15 10:30:00.1234567 +00:00", ".123456789", "1705314600.123456789")]
    public async Task GetBytesFollowTheStringAsync(string sql, string utc, string fraction, string jsonSeconds)
    {
        var text = ExpectedLocalText(utc, fraction, jsonSeconds);
        var bytes = OldArrowConversions ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text);
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value and the de-DE culture
    // When GetChars reads it
    // Then the characters are the GetString text
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", "2024-01-15 10:30:00 +00:00", "", "1705314600")]
    [InlineData("'2024-01-15 10:30:00.123456789 +00:00'::TIMESTAMP_LTZ(9)", "2024-01-15 10:30:00.1234567 +00:00", ".123456789", "1705314600.123456789")]
    public async Task GetCharsFollowTheStringAsync(string sql, string utc, string fraction, string jsonSeconds)
    {
        var text = ExpectedLocalText(utc, fraction, jsonSeconds);
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, text);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetFieldValue reads it
    // Then DateTimeOffset and object match GetValue, and DateTime, long and string throw InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        var expected = InTimeZone("2024-01-15 10:30:00 +00:00", TimeZoneInfo.Local);
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Equal(expected, Assert.IsType<DateTimeOffset>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetGuid reads it
    // Then the read fails
    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_LTZ value
    // When GetArray, GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)")]
    [InlineData("NULL::TIMESTAMP_LTZ")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL TIMESTAMP_LTZ value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::TIMESTAMP_LTZ", reader =>
        {
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(string.Empty, reader.GetTextReader(0).ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            AssertNullCopyGetters(reader);

            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private static void AssertNullCopyGetters(DbDataReader reader)
    {
        var newDriver = BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw");
        var copiesNothing = !ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled);
        if (copiesNothing)
        {
            Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
            using var stream = reader.GetStream(0);
            Assert.Equal(-1, stream.ReadByte());
            return;
        }

        if (newDriver)
        {
            GetterMatrix.AssertSnowflakeError(() => reader.GetBytes(0, 0, null, 0, 0), InvalidDataConversion);
            GetterMatrix.AssertSnowflakeError(() => reader.GetChars(0, 0, null, 0, 0), InvalidDataConversion);
            GetterMatrix.AssertSnowflakeError(() => reader.GetStream(0), InvalidDataConversion);
            return;
        }

        Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
        Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
        Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
    }

    private async Task OnRowInSessionTimeZoneAsync(
        string timeZone, string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken)
    {
        var baseConnectionString = _fixture.Factory.Create(_output).ConnectionString;
        using var connection = _fixture.Factory.Create(_output, $"{baseConnectionString};HonorSessionTimezone=true");
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);

        using var alter = connection.CreateCommand();
        alter.CommandText = $"ALTER SESSION SET TIMEZONE = '{timeZone}'";
        await alter.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);

        using var command = connection.CreateCommand();
        command.CommandText = "SELECT " + selectList;
        using var reader = await command.ExecuteReaderAsync(cancellationToken).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        assert(reader);
    }

    private static DateTimeOffset ParseDateTimeOffset(string text) => DateTimeOffset.Parse(text, CultureInfo.InvariantCulture);

    private static DateTimeOffset InTimeZone(string utc, TimeZoneInfo timeZone)
    {
        var instant = ParseDateTimeOffset(utc);
        return instant.ToOffset(timeZone.GetUtcOffset(instant));
    }

    private static TimeSpan ReadTimeSpan(DbDataReader reader) => reader is OldSnowflakeDbDataReader old
        ? old.GetTimeSpan(0)
        : Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);

    private static DateTimeKind ExpectedSessionKind(TimeZoneInfo sessionTimeZone)
    {
        var alwaysUnspecified = BehaviorDifference.NewDriverOnly("BD#timestamp-ltz-get-date-time-unspecified-kind") && !OldConversionsFlag.IsEnabled;
        if (alwaysUnspecified || !ResultFormatLane.IsJson || sessionTimeZone.Equals(TimeZoneInfo.Local))
            return DateTimeKind.Unspecified;

        return DateTimeKind.Local;
    }

    private static string ExpectedLocalText(string utc, string fraction, string jsonSeconds)
    {
        var value = InTimeZone(utc, TimeZoneInfo.Local);
        var defaultText = value.ToString("MM/dd/yyyy HH:mm:ss", CultureInfo.InvariantCulture) + fraction
            + value.ToString(" zzz", CultureInfo.InvariantCulture);
        return ExpectedText(defaultText, value, jsonSeconds);
    }

    private static string ExpectedText(string defaultText, DateTimeOffset value, string jsonSeconds)
    {
        if (BehaviorDifference.NewDriverOnly("BD#timestamp-ltz-get-string-invariant-date-time-offset") && !OldConversionsFlag.IsEnabled)
            return defaultText;

        return ResultFormatLane.IsJson ? jsonSeconds : value.ToString("dd.MM.yyyy HH:mm:ss zzz", CultureInfo.InvariantCulture);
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

    private sealed class StructuredRow
    {
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TimestampLtzGetterMatrixTest : TimestampLtzGetterMatrixTestBase
{
    public TimestampLtzGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TimestampLtzGetterMatrixOldConversionsTest : TimestampLtzGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public TimestampLtzGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
