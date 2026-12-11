extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class DateGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected DateGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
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

    public static TheoryData<string, string, int> Dates() => new()
    {
        { "'2024-01-02'::DATE", "2024-01-02", 19_724 },
        { "'1970-01-01'::DATE", "1970-01-01", 0 },
        { "'1969-12-31'::DATE", "1969-12-31", -1 },
        { "'1900-01-01'::DATE", "1900-01-01", -25_567 },
        { "'0001-01-01'::DATE", "0001-01-01", -719_162 },
        { "'9999-12-31'::DATE", "9999-12-31", 2_932_896 },
        { "'2024-02-29'::DATE", "2024-02-29", 19_782 },
    };

    // Given a DATE column named D
    // When its metadata is read
    // Then the field type is DateTime and the Snowflake type name is DATE
    [SnowflakeFact]
    public async Task MetadataIsDateAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-02'::DATE AS D", reader =>
        {
            Assert.Equal(typeof(DateTime), reader.GetFieldType(0));
            Assert.Equal("DATE", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("D", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(DateTime), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.DATE, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetValue and GetDateTime read it
    // Then the value is that date at midnight with an unspecified kind
    [SnowflakeTheory]
    [MemberData(nameof(Dates))]
    public async Task GetValueAndGetDateTimeAreTheDateAtMidnightAsync(string sql, string date, int days)
    {
        _ = days;
        var expected = DateTime.ParseExact(date, "yyyy-MM-dd", CultureInfo.InvariantCulture);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = Assert.IsType<DateTime>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(TimeSpan.Zero, value.TimeOfDay);
            Assert.Equal(DateTimeKind.Unspecified, value.Kind);
            Assert.Equal(expected, reader.GetDateTime(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetString and GetTextReader read it
    // Then the text is the date in the default DATE_OUTPUT_FORMAT
    [SnowflakeTheory]
    [MemberData(nameof(Dates))]
    public async Task GetStringIsTheIsoDateAsync(string sql, string date, int days)
    {
        _ = days;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(date, reader.GetString(0));
            Assert.Equal(date, reader.GetTextReader(0).ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value and the th-TH culture
    // When GetString reads it
    // Then the text is the Gregorian date, and the previous driver's text has the Thai Buddhist year
    [SnowflakeFact]
    public async Task GetStringIgnoresTheCalendarOfTheCurrentCultureAsync()
    {
        await OnRowInCultureAsync("th-TH", "'2024-01-02'::DATE", reader =>
        {
            var invariant = BehaviorDifference.NewDriverOnly("BD#date-get-string-invariant-culture") && !OldConversionsFlag.IsEnabled;
            Assert.Equal(invariant ? "2024-01-02" : "2567-01-02", reader.GetString(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetChar reads it
    // Then the previous driver's JSON conversion returns the first character of GetString, and every other read fails
    [SnowflakeTheory]
    [InlineData("'2024-01-02'::DATE", '2')]
    [InlineData("'0001-01-01'::DATE", '0')]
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

    // Given a DATE value
    // When GetInt32, GetInt64, GetDecimal, GetDouble and GetFloat read it
    // Then the value is the days since 1 January 1970, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [MemberData(nameof(Dates))]
    public async Task WideNumbersAreTheDayCountAsync(string sql, string date, int days)
    {
        _ = date;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
            {
                GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
            else
            {
                Assert.Equal(days, reader.GetInt32(0));
                Assert.Equal(days, reader.GetInt64(0));
                Assert.Equal(days, reader.GetDecimal(0));
                Assert.Equal(days, reader.GetDouble(0));
                Assert.Equal(days, reader.GetFloat(0));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value whose day count fits the target
    // When GetInt16 and GetByte read it
    // Then the value is the day count, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'1970-01-01'::DATE", 0)]
    [InlineData("'1970-09-13'::DATE", 255)]
    public async Task NarrowIntegersAreTheDayCountWhenItFitsAsync(string sql, int days)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
            {
                GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
            else
            {
                Assert.Equal((short)days, reader.GetInt16(0));
                Assert.Equal((byte)days, reader.GetByte(0));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value whose day count does not fit the target
    // When GetInt16 or GetByte reads it
    // Then the read fails
    [SnowflakeTheory]
    [InlineData("'1969-12-31'::DATE", false)]
    [InlineData("'2024-01-02'::DATE", false)]
    [InlineData("'0001-01-01'::DATE", true)]
    [InlineData("'9999-12-31'::DATE", true)]
    public async Task NarrowIntegersFailWhenTheDayCountDoesNotFitAsync(string sql, bool beyondInt16)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (beyondInt16)
                GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetBoolean reads it
    // Then the value is true when the day count starts with 1, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'2024-01-02'::DATE", true)]
    [InlineData("'1970-01-01'::DATE", false)]
    [InlineData("'1969-12-31'::DATE", false)]
    [InlineData("'9999-12-31'::DATE", false)]
    public async Task GetBooleanReadsTheFirstDigitOfTheDayCountAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            else
                Assert.Equal(expected, reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value and the de-DE culture
    // When GetBytes and GetStream read it
    // Then the bytes are the UTF-8 of the GetString text, the previous driver's JSON conversion copies the day count and its Arrow conversion the de-DE DateTime in ASCII
    [SnowflakeTheory]
    [InlineData("'2024-01-02'::DATE", "2024-01-02", 19_724, "02.01.2024 00:00:00")]
    [InlineData("'1969-12-31'::DATE", "1969-12-31", -1, "31.12.1969 00:00:00")]
    public async Task GetBytesFollowTheStringAsync(string sql, string date, int days, string germanDateTime)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var text = CopiedText(date, days, germanDateTime);
            var bytes = OldArrowConversions ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value and the de-DE culture
    // When GetChars reads it
    // Then the characters are the GetString text, the previous driver's JSON conversion copies the day count and its Arrow conversion the de-DE DateTime
    [SnowflakeTheory]
    [InlineData("'2024-01-02'::DATE", "2024-01-02", 19_724, "02.01.2024 00:00:00")]
    [InlineData("'1969-12-31'::DATE", "1969-12-31", -1, "31.12.1969 00:00:00")]
    public async Task GetCharsFollowTheStringAsync(string sql, string date, int days, string germanDateTime)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, CopiedText(date, days, germanDateTime));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetFieldValue reads it
    // Then DateTime and object match GetValue, and TimeSpan, int and string throw InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        var expected = new DateTime(2024, 1, 2, 0, 0, 0, DateTimeKind.Unspecified);
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-02'::DATE", reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<DateTime>(0));
            Assert.Equal(expected, Assert.IsType<DateTime>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<TimeSpan>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetGuid reads it
    // Then the read fails
    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-02'::DATE", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetTimeSpan reads it
    // Then the read throws error 270003
    [SnowflakeFact]
    public async Task GetTimeSpanFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'2024-01-02'::DATE", reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DATE value
    // When GetArray, GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("'2024-01-02'::DATE")]
    [InlineData("NULL::DATE")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL DATE value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::DATE", reader =>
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

    private static string CopiedText(string date, int days, string germanDateTime)
    {
        if (BehaviorDifference.NewDriverOnly("BD#date-copy-getters-follow-get-string") && !OldConversionsFlag.IsEnabled)
            return date;

        return ResultFormatLane.IsJson ? days.ToString(CultureInfo.InvariantCulture) : germanDateTime;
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
public sealed class DateGetterMatrixTest : DateGetterMatrixTestBase
{
    public DateGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DateGetterMatrixOldConversionsTest : DateGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public DateGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
