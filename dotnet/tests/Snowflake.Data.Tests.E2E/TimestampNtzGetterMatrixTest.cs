extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class TimestampNtzGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected TimestampNtzGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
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
        { "'1970-01-01 00:00:00'::TIMESTAMP_NTZ(0)", "1970-01-01 00:00:00", "0" },
        { "'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", "2024-01-15 10:30:00", "1705314600" },
        { "'2024-01-15 10:30:00.123'::TIMESTAMP_NTZ(3)", "2024-01-15 10:30:00.123", "1705314600.123" },
        { "'2024-01-15 10:30:00.123456'::TIMESTAMP_NTZ(6)", "2024-01-15 10:30:00.123456", "1705314600.123456" },
        { "'2024-01-15 10:30:00.1234567'::TIMESTAMP_NTZ(7)", "2024-01-15 10:30:00.1234567", "1705314600.1234567" },
        { "'2024-01-15 10:30:00.12345678'::TIMESTAMP_NTZ(8)", "2024-01-15 10:30:00.1234567", "1705314600.12345678" },
        { "'2024-01-15 10:30:00.123456789'::TIMESTAMP_NTZ(9)", "2024-01-15 10:30:00.1234567", "1705314600.123456789" },
        { "'2024-01-15 10:30:00'::TIMESTAMP_NTZ", "2024-01-15 10:30:00", "1705314600.000000000" },
        { "'1969-12-31 23:59:59.5'::TIMESTAMP_NTZ(1)", "1969-12-31 23:59:59.5", "-0.5" },
        { "'1900-01-01 00:00:00'::TIMESTAMP_NTZ(9)", "1900-01-01 00:00:00", "-2208988800.000000000" },
        { "'0001-01-01 00:00:00'::TIMESTAMP_NTZ(9)", "0001-01-01 00:00:00", "-62135596800.000000000" },
        { "'9999-12-31 23:59:59.9999999'::TIMESTAMP_NTZ(7)", "9999-12-31 23:59:59.9999999", "253402300799.9999999" },
    };

    public static TheoryData<string, string, string, string> Texts() => new()
    {
        { "'1970-01-01 00:00:00'::TIMESTAMP_NTZ(0)", "01/01/1970 00:00:00", "1970-01-01 00:00:00", "0" },
        { "'2024-01-15 10:30:00.123'::TIMESTAMP_NTZ(3)", "01/15/2024 10:30:00.123", "2024-01-15 10:30:00.123", "1705314600.123" },
        { "'2024-01-15 10:30:00.1'::TIMESTAMP_NTZ(3)", "01/15/2024 10:30:00.100", "2024-01-15 10:30:00.1", "1705314600.100" },
        { "'2024-01-15 10:30:00.123456789'::TIMESTAMP_NTZ(9)", "01/15/2024 10:30:00.123456789", "2024-01-15 10:30:00.1234567", "1705314600.123456789" },
        { "'2024-01-15 10:30:00'::TIMESTAMP_NTZ", "01/15/2024 10:30:00.000000000", "2024-01-15 10:30:00", "1705314600.000000000" },
        { "'1969-12-31 23:59:59.5'::TIMESTAMP_NTZ(1)", "12/31/1969 23:59:59.5", "1969-12-31 23:59:59.5", "-0.5" },
        { "'0001-01-01 00:00:00'::TIMESTAMP_NTZ(9)", "01/01/0001 00:00:00.000000000", "0001-01-01 00:00:00", "-62135596800.000000000" },
    };

    // Given a TIMESTAMP_NTZ(3) column named T
    // When its metadata is read
    // Then the field type is DateTime and the Snowflake type name is TIMESTAMP_NTZ
    [SnowflakeFact]
    public async Task MetadataIsTimestampNtzAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00.123'::TIMESTAMP_NTZ(3) AS T", reader =>
        {
            Assert.Equal(typeof(DateTime), reader.GetFieldType(0));
            Assert.Equal("TIMESTAMP_NTZ", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("T", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(DateTime), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.TIMESTAMP_NTZ, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetValue and GetDateTime read it
    // Then the value is the wall-clock date and time with an unspecified kind, truncated to 100 ns
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task GetValueAndGetDateTimeAreTheWallClockDateTimeAsync(string sql, string dateTime, string jsonSeconds)
    {
        _ = jsonSeconds;
        var expected = ParseDateTime(dateTime);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = Assert.IsType<DateTime>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(DateTimeKind.Unspecified, value.Kind);
            Assert.Equal(expected, reader.GetDateTime(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ(9) value before the Unix epoch with digits below 100 ns
    // When GetDateTime reads it
    // Then it rounds down to a tick, and old JSON conversions drop those digits toward the epoch
    [SnowflakeFact]
    public async Task DigitsBelowATickBeforeTheEpochAsync()
    {
        var oldJson = ResultFormatLane.IsJson
            && (!BehaviorDifference.NewDriverOnly("BD#timestamp-ntz-before-epoch-rounds-down-below-a-tick") || OldConversionsFlag.IsEnabled);
        var expected = ParseDateTime(oldJson ? "1969-12-31 23:59:59.1234568" : "1969-12-31 23:59:59.1234567");
        await GetterMatrix.OnRowAsync(_fixture, _output, "'1969-12-31 23:59:59.123456789'::TIMESTAMP_NTZ(9)", reader =>
        {
            Assert.Equal(expected, reader.GetDateTime(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetTimeSpan reads it
    // Then both drivers throw error 270003
    [SnowflakeFact]
    public async Task GetTimeSpanFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetDecimal, GetDouble and GetFloat read it
    // Then the value is the seconds since the Unix epoch, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task FloatingPointAndDecimalAreTheSecondsSinceTheEpochAsync(string sql, string dateTime, string jsonSeconds)
    {
        _ = dateTime;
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

    // Given a TIMESTAMP_NTZ(0) value
    // When the integer getters read it
    // Then the value is the whole seconds since the epoch when it fits, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:00'::TIMESTAMP_NTZ(0)", 0L)]
    [InlineData("'1970-01-01 00:04:15'::TIMESTAMP_NTZ(0)", 255L)]
    [InlineData("'1969-12-31 23:59:59'::TIMESTAMP_NTZ(0)", -1L)]
    [InlineData("'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", 1_705_314_600L)]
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
            }
            else
            {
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
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value with ten or more digits of whole seconds and a scale with fractional digits
    // When the integer getters read it
    // Then the read fails, and legacy JSON overflows every type narrower than long before reaching the decimal point
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00'::TIMESTAMP_NTZ(3)")]
    [InlineData("'2024-01-15 10:30:00.123456789'::TIMESTAMP_NTZ(9)")]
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

    // Given a TIMESTAMP_NTZ value with few digits of whole seconds and a scale with fractional digits
    // When the integer getters read it
    // Then the read fails, and legacy JSON throws FormatException at the decimal point
    [SnowflakeFact]
    public async Task IntegersFailAtTheDecimalPointForShortSecondsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'1970-01-01 00:00:12.5'::TIMESTAMP_NTZ(1)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetBoolean reads it
    // Then it is true when the seconds since the epoch start with 1, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01'::TIMESTAMP_NTZ(0)", true)]
    [InlineData("'1970-01-01 00:00:00'::TIMESTAMP_NTZ(0)", false)]
    [InlineData("'1969-12-31 23:59:59'::TIMESTAMP_NTZ(0)", false)]
    [InlineData("'2024-01-15 10:30:00.123'::TIMESTAMP_NTZ(3)", true)]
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

    // Given a TIMESTAMP_NTZ value
    // When GetChar reads it
    // Then the previous driver's JSON conversion returns the first character of GetString, and every other read fails
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01'::TIMESTAMP_NTZ(0)", '1')]
    [InlineData("'1969-12-31 23:59:59'::TIMESTAMP_NTZ(0)", '-')]
    [InlineData("'2024-01-15 10:30:00.123'::TIMESTAMP_NTZ(3)", '1')]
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

    // Given a TIMESTAMP_NTZ value and the de-DE culture
    // When GetString and GetTextReader read it
    // Then the text is the DateTime in the invariant culture with the scale's fractional digits, the previous driver's JSON text is the seconds and its Arrow text is the de-DE DateTime
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetStringIsTheInvariantDateTimeAsync(string sql, string defaultText, string dateTime, string jsonSeconds)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var expected = ExpectedText(defaultText, dateTime, jsonSeconds);
            Assert.Equal(expected, reader.GetString(0));
            Assert.Equal(expected, reader.GetTextReader(0).ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value and the de-DE culture
    // When GetBytes and GetStream read it
    // Then the bytes are the GetString text in UTF-8, and in ASCII for the previous driver's Arrow conversion
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", "01/15/2024 10:30:00", "2024-01-15 10:30:00", "1705314600")]
    [InlineData("'2024-01-15 10:30:00.123456789'::TIMESTAMP_NTZ(9)", "01/15/2024 10:30:00.123456789", "2024-01-15 10:30:00.1234567", "1705314600.123456789")]
    public async Task GetBytesFollowTheStringAsync(string sql, string defaultText, string dateTime, string jsonSeconds)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var text = ExpectedText(defaultText, dateTime, jsonSeconds);
            var bytes = OldArrowConversions ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value and the de-DE culture
    // When GetChars reads it
    // Then the characters are the GetString text
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", "01/15/2024 10:30:00", "2024-01-15 10:30:00", "1705314600")]
    [InlineData("'2024-01-15 10:30:00.123456789'::TIMESTAMP_NTZ(9)", "01/15/2024 10:30:00.123456789", "2024-01-15 10:30:00.1234567", "1705314600.123456789")]
    public async Task GetCharsFollowTheStringAsync(string sql, string defaultText, string dateTime, string jsonSeconds)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, ExpectedText(defaultText, dateTime, jsonSeconds));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetFieldValue reads it
    // Then DateTime and object match GetValue, and DateTimeOffset, long and string throw InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        var expected = new DateTime(2024, 1, 15, 10, 30, 0, DateTimeKind.Unspecified);
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<DateTime>(0));
            Assert.Equal(expected, Assert.IsType<DateTime>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetGuid reads it
    // Then the read fails
    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_NTZ value
    // When GetArray, GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00'::TIMESTAMP_NTZ(0)")]
    [InlineData("NULL::TIMESTAMP_NTZ")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL TIMESTAMP_NTZ value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::TIMESTAMP_NTZ", reader =>
        {
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(string.Empty, reader.GetTextReader(0).ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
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

    private static DateTime ParseDateTime(string text) => DateTime.Parse(text, CultureInfo.InvariantCulture);

    private static TimeSpan ReadTimeSpan(DbDataReader reader) => reader is OldSnowflakeDbDataReader old
        ? old.GetTimeSpan(0)
        : Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);

    private static string ExpectedText(string defaultText, string dateTime, string jsonSeconds)
    {
        if (BehaviorDifference.NewDriverOnly("BD#timestamp-ntz-get-string-invariant-date-time") && !OldConversionsFlag.IsEnabled)
            return defaultText;

        return ResultFormatLane.IsJson ? jsonSeconds : ParseDateTime(dateTime).ToString("dd.MM.yyyy HH:mm:ss", CultureInfo.InvariantCulture);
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
public sealed class TimestampNtzGetterMatrixTest : TimestampNtzGetterMatrixTestBase
{
    public TimestampNtzGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TimestampNtzGetterMatrixOldConversionsTest : TimestampNtzGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public TimestampNtzGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
