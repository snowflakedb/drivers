extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class TimestampTzGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected TimestampTzGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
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
        { "'1970-01-01 00:00:00 +00:00'::TIMESTAMP_TZ(0)", "1970-01-01 00:00:00 +00:00", "0 1440" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ(0)", "2024-01-15 10:30:00 +00:00", "1705314600 1440" },
        { "'2024-01-15 10:30:00.123 +05:30'::TIMESTAMP_TZ(3)", "2024-01-15 10:30:00.123 +05:30", "1705294800.123 1770" },
        { "'2024-01-15 10:30:00 -05:30'::TIMESTAMP_TZ(0)", "2024-01-15 10:30:00 -05:30", "1705334400 1110" },
        { "'2024-01-15 10:30:00.123456 -08:00'::TIMESTAMP_TZ(6)", "2024-01-15 10:30:00.123456 -08:00", "1705343400.123456 960" },
        { "'2024-01-15 10:30:00.123456789 +14:00'::TIMESTAMP_TZ(9)", "2024-01-15 10:30:00.1234567 +14:00", "1705264200.123456789 2280" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ", "2024-01-15 10:30:00 +00:00", "1705314600.000000000 1440" },
        { "'1969-12-31 23:59:59.5 +00:00'::TIMESTAMP_TZ(1)", "1969-12-31 23:59:59.5 +00:00", "-0.5 1440" },
        { "'0001-01-01 00:00:00 +00:00'::TIMESTAMP_TZ(9)", "0001-01-01 00:00:00 +00:00", "-62135596800.000000000 1440" },
        { "'9999-12-31 23:59:59.9999999 +00:00'::TIMESTAMP_TZ(7)", "9999-12-31 23:59:59.9999999 +00:00", "253402300799.9999999 1440" },
    };

    public static TheoryData<string, string, string, string> Texts() => new()
    {
        { "'1970-01-01 00:00:00 +00:00'::TIMESTAMP_TZ(0)", "01/01/1970 00:00:00 +00:00", "1970-01-01 00:00:00 +00:00", "0 1440" },
        { "'2024-01-15 10:30:00.123 +05:30'::TIMESTAMP_TZ(3)", "01/15/2024 10:30:00.123 +05:30", "2024-01-15 10:30:00.123 +05:30", "1705294800.123 1770" },
        { "'2024-01-15 10:30:00.1 -05:30'::TIMESTAMP_TZ(3)", "01/15/2024 10:30:00.100 -05:30", "2024-01-15 10:30:00.1 -05:30", "1705334400.100 1110" },
        { "'2024-01-15 10:30:00.123456789 +14:00'::TIMESTAMP_TZ(9)", "01/15/2024 10:30:00.123456789 +14:00", "2024-01-15 10:30:00.1234567 +14:00", "1705264200.123456789 2280" },
        { "'2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ", "01/15/2024 10:30:00.000000000 +00:00", "2024-01-15 10:30:00 +00:00", "1705314600.000000000 1440" },
        { "'1969-12-31 23:59:59.5 +00:00'::TIMESTAMP_TZ(1)", "12/31/1969 23:59:59.5 +00:00", "1969-12-31 23:59:59.5 +00:00", "-0.5 1440" },
        { "'0001-01-01 00:00:00 +00:00'::TIMESTAMP_TZ(9)", "01/01/0001 00:00:00.000000000 +00:00", "0001-01-01 00:00:00 +00:00", "-62135596800.000000000 1440" },
    };

    // Given a TIMESTAMP_TZ(3) column named T
    // When its metadata is read
    // Then the field type is DateTimeOffset and the Snowflake type name is TIMESTAMP_TZ
    [SnowflakeFact]
    public async Task MetadataIsTimestampTzAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00.123 +05:30'::TIMESTAMP_TZ(3) AS T", reader =>
        {
            Assert.Equal(typeof(DateTimeOffset), reader.GetFieldType(0));
            Assert.Equal("TIMESTAMP_TZ", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("T", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(DateTimeOffset), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.TIMESTAMP_TZ, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetValue and GetFieldValue<DateTimeOffset> read it
    // Then the value is the instant at the stored offset, minutes included, truncated to 100 ns
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task GetValueIsTheDateTimeOffsetAtTheStoredOffsetAsync(string sql, string dateTimeOffset, string jsonText)
    {
        _ = jsonText;
        var expected = ParseDateTimeOffset(dateTimeOffset);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(expected.Offset, value.Offset);
            Assert.Equal(value, reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Equal(value.Offset, reader.GetFieldValue<DateTimeOffset>(0).Offset);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetDateTime reads it
    // Then the value is the wall-clock date and time at the stored offset with an unspecified kind, and the previous driver's JSON conversion throws error 270003
    [SnowflakeTheory]
    [MemberData(nameof(Timestamps))]
    public async Task GetDateTimeIsTheWallClockAtTheOffsetAsync(string sql, string dateTimeOffset, string jsonText)
    {
        _ = jsonText;
        var expected = ParseDateTimeOffset(dateTimeOffset).DateTime;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldJsonConversions)
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(0), InvalidDataConversion);
            }
            else
            {
                var value = reader.GetDateTime(0);
                Assert.Equal(expected, value);
                Assert.Equal(DateTimeKind.Unspecified, value.Kind);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ(9) value before the Unix epoch with digits below 100 ns
    // When GetValue reads it
    // Then it rounds down to a tick at the stored offset, and old JSON conversions drop those digits toward the epoch
    [SnowflakeFact]
    public async Task DigitsBelowATickBeforeTheEpochAsync()
    {
        var oldJson = ResultFormatLane.IsJson
            && (!BehaviorDifference.NewDriverOnly("BD#timestamp-tz-before-epoch-rounds-down-below-a-tick") || OldConversionsFlag.IsEnabled);
        var expected = ParseDateTimeOffset(oldJson ? "1970-01-01 05:30:00 +05:30" : "1970-01-01 05:29:59.9999999 +05:30");
        await GetterMatrix.OnRowAsync(_fixture, _output, "'1970-01-01 05:29:59.999999999 +05:30'::TIMESTAMP_TZ(9)", reader =>
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(expected.Offset, value.Offset);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetTimeSpan reads it
    // Then both drivers throw error 270003
    [SnowflakeFact]
    public async Task GetTimeSpanFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ(0)", reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value with ten digits of whole seconds since the epoch
    // When the numeric getters read it
    // Then the read fails, and legacy JSON overflows every integer type narrower than long before reaching the end of the seconds
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ(0)")]
    [InlineData("'2024-01-15 10:30:00.123456789 +05:30'::TIMESTAMP_TZ(9)")]
    public async Task NumericGettersFailForLongSecondsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value with few digits of whole seconds since the epoch
    // When the numeric getters read it
    // Then the read fails, and legacy JSON throws FormatException at the space before the timezone
    [SnowflakeFact]
    public async Task NumericGettersFailForShortSecondsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'1970-01-01 00:00:12 +00:00'::TIMESTAMP_TZ(0)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetBoolean reads it
    // Then it is true when the JSON seconds and timezone text starts with 1, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01 +00:00'::TIMESTAMP_TZ(0)", true)]
    [InlineData("'1970-01-01 00:00:00 +00:00'::TIMESTAMP_TZ(0)", false)]
    [InlineData("'1969-12-31 23:59:59 +00:00'::TIMESTAMP_TZ(0)", false)]
    [InlineData("'2024-01-15 10:30:00.123 +05:30'::TIMESTAMP_TZ(3)", true)]
    public async Task GetBooleanReadsTheFirstCharacterOfTheJsonTextAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            else
                Assert.Equal(expected, reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetChar reads it
    // Then the previous driver's JSON conversion returns the first character of GetString, and every other read fails
    [SnowflakeTheory]
    [InlineData("'1970-01-01 00:00:01 +00:00'::TIMESTAMP_TZ(0)", '1')]
    [InlineData("'1969-12-31 23:59:59 +00:00'::TIMESTAMP_TZ(0)", '-')]
    [InlineData("'2024-01-15 10:30:00.123 +05:30'::TIMESTAMP_TZ(3)", '1')]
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

    // Given a TIMESTAMP_TZ value and the de-DE culture
    // When GetString and GetTextReader read it
    // Then the text is the DateTimeOffset in the invariant culture with the scale's fractional digits, the previous driver's JSON text is the seconds and timezone, and its Arrow text is the de-DE DateTimeOffset
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetStringIsTheInvariantDateTimeOffsetAsync(string sql, string defaultText, string dateTimeOffset, string jsonText)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var text = ExpectedText(defaultText, dateTimeOffset, jsonText);
            Assert.Equal(text, reader.GetString(0));
            Assert.Equal(text, reader.GetTextReader(0).ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value and the de-DE culture
    // When GetBytes and GetStream read it
    // Then the bytes are the GetString text in UTF-8, and in ASCII for the previous driver's Arrow conversion
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ(0)", "01/15/2024 10:30:00 +00:00", "2024-01-15 10:30:00 +00:00", "1705314600 1440")]
    [InlineData("'2024-01-15 10:30:00.123456789 +14:00'::TIMESTAMP_TZ(9)", "01/15/2024 10:30:00.123456789 +14:00", "2024-01-15 10:30:00.1234567 +14:00", "1705264200.123456789 2280")]
    public async Task GetBytesFollowTheStringAsync(string sql, string defaultText, string dateTimeOffset, string jsonText)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var text = ExpectedText(defaultText, dateTimeOffset, jsonText);
            var bytes = OldArrowConversions ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value and the de-DE culture
    // When GetChars reads it
    // Then the characters are the GetString text
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ(0)", "01/15/2024 10:30:00 +00:00", "2024-01-15 10:30:00 +00:00", "1705314600 1440")]
    [InlineData("'2024-01-15 10:30:00.123456789 +14:00'::TIMESTAMP_TZ(9)", "01/15/2024 10:30:00.123456789 +14:00", "2024-01-15 10:30:00.1234567 +14:00", "1705264200.123456789 2280")]
    public async Task GetCharsFollowTheStringAsync(string sql, string defaultText, string dateTimeOffset, string jsonText)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, ExpectedText(defaultText, dateTimeOffset, jsonText));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetFieldValue reads it
    // Then DateTimeOffset and object match GetValue, and DateTime, long and string throw InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        var expected = new DateTimeOffset(2024, 1, 15, 10, 30, 0, TimeSpan.FromHours(-8));
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 -08:00'::TIMESTAMP_TZ(0)", reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Equal(expected, Assert.IsType<DateTimeOffset>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetGuid reads it
    // Then the read fails
    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ(0)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIMESTAMP_TZ value
    // When GetArray, GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("'2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ(0)")]
    [InlineData("NULL::TIMESTAMP_TZ")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL TIMESTAMP_TZ value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::TIMESTAMP_TZ", reader =>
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

    private static DateTimeOffset ParseDateTimeOffset(string text) => DateTimeOffset.Parse(text, CultureInfo.InvariantCulture);

    private static TimeSpan ReadTimeSpan(DbDataReader reader) => reader is OldSnowflakeDbDataReader old
        ? old.GetTimeSpan(0)
        : Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);

    private static string ExpectedText(string defaultText, string dateTimeOffset, string jsonText)
    {
        if (BehaviorDifference.NewDriverOnly("BD#timestamp-tz-get-string-invariant-date-time-offset") && !OldConversionsFlag.IsEnabled)
            return defaultText;

        return ResultFormatLane.IsJson
            ? jsonText
            : ParseDateTimeOffset(dateTimeOffset).ToString("dd.MM.yyyy HH:mm:ss zzz", CultureInfo.InvariantCulture);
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
public sealed class TimestampTzGetterMatrixTest : TimestampTzGetterMatrixTestBase
{
    public TimestampTzGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TimestampTzGetterMatrixOldConversionsTest : TimestampTzGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public TimestampTzGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
