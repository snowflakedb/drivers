extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class TimeGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;

    private static readonly DateTime Midnight = new(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected TimeGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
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

    public static TheoryData<string, string, string, string> Times() => new()
    {
        { "'00:00:00'::TIME(0)", "00:00:00", "0", "00:00:00" },
        { "'12:34:56'::TIME(0)", "12:34:56", "45296", "12:34:56" },
        { "'12:34:56.123'::TIME(3)", "12:34:56.123", "45296.123", "12:34:56.123" },
        { "'12:34:56.1234'::TIME(4)", "12:34:56.1234", "45296.1234", "12:34:56.1234" },
        { "'12:34:56.12345'::TIME(5)", "12:34:56.12345", "45296.12345", "12:34:56.12345" },
        { "'12:34:56.123456'::TIME(6)", "12:34:56.123456", "45296.123456", "12:34:56.123456" },
        { "'12:34:56'::TIME(9)", "12:34:56", "45296.000000000", "12:34:56.000000000" },
        { "'12:34:56.123456789'::TIME(9)", "12:34:56.1234567", "45296.123456789", "12:34:56.123456789" },
        { "'23:59:59.999999999'::TIME(0)", "23:59:59", "86399", "23:59:59" },
        { "'23:59:59.999999999'::TIME(1)", "23:59:59.9", "86399.9", "23:59:59.9" },
        { "'23:59:59.999999999'::TIME(2)", "23:59:59.99", "86399.99", "23:59:59.99" },
        { "'23:59:59.999999999'::TIME(3)", "23:59:59.999", "86399.999", "23:59:59.999" },
        { "'23:59:59.999999999'::TIME(4)", "23:59:59.9999", "86399.9999", "23:59:59.9999" },
        { "'23:59:59.999999999'::TIME(5)", "23:59:59.99999", "86399.99999", "23:59:59.99999" },
        { "'23:59:59.999999999'::TIME(6)", "23:59:59.999999", "86399.999999", "23:59:59.999999" },
        { "'23:59:59.999999999'::TIME(7)", "23:59:59.9999999", "86399.9999999", "23:59:59.9999999" },
        { "'23:59:59.999999999'::TIME(8)", "23:59:59.9999999", "86399.99999999", "23:59:59.99999999" },
        { "'23:59:59.999999999'::TIME(9)", "23:59:59.9999999", "86399.999999999", "23:59:59.999999999" },
        { "'00:00:00.0000001'::TIME(9)", "00:00:00.0000001", "0.000000100", "00:00:00.000000100" },
        { "'00:00:00.00000005'::TIME(9)", "00:00:00", "0.000000050", "00:00:00.000000050" },
    };

    // Given a TIME(3) column named T
    // When its metadata is read
    // Then the field type is DateTime and the Snowflake type name is TIME
    [SnowflakeFact]
    public async Task MetadataIsTimeAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'12:34:56.123'::TIME(3) AS T", reader =>
        {
            Assert.Equal(typeof(DateTime), reader.GetFieldType(0));
            Assert.Equal("TIME", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("T", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(DateTime), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.TIME, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetValue and GetDateTime read it
    // Then the value is that time on 1 January 1970 with an unspecified kind, truncated to 100 ns
    [SnowflakeTheory]
    [MemberData(nameof(Times))]
    public async Task GetValueAndGetDateTimeAreTheTimeOnTheEpochAsync(string sql, string time, string jsonSeconds, string text)
    {
        _ = (jsonSeconds, text);
        var expected = Midnight + TimeSpan.Parse(time, CultureInfo.InvariantCulture);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var value = Assert.IsType<DateTime>(reader.GetValue(0));
            Assert.Equal(expected, value);
            Assert.Equal(DateTimeKind.Unspecified, value.Kind);
            Assert.Equal(expected, reader.GetDateTime(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetTimeSpan reads it
    // Then the value is the time since midnight, truncated to 100 ns
    [SnowflakeTheory]
    [MemberData(nameof(Times))]
    public async Task GetTimeSpanIsTheTimeSinceMidnightAsync(string sql, string time, string jsonSeconds, string text)
    {
        _ = (jsonSeconds, text);
        var expected = TimeSpan.Parse(time, CultureInfo.InvariantCulture);
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected, ReadTimeSpan(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetDecimal, GetDouble and GetFloat read it
    // Then the value is the seconds since midnight, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [MemberData(nameof(Times))]
    public async Task FloatingPointAndDecimalAreTheSecondsSinceMidnightAsync(string sql, string time, string jsonSeconds, string text)
    {
        _ = (time, text);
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

    // Given a TIME(0) value
    // When the integer getters read it
    // Then the value is the whole seconds since midnight when it fits, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'00:00:00'::TIME(0)", 0L)]
    [InlineData("'00:04:15'::TIME(0)", 255L)]
    [InlineData("'12:34:56'::TIME(0)", 45_296L)]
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
                if (seconds <= short.MaxValue)
                    Assert.Equal((short)seconds, reader.GetInt16(0));
                else
                    GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(OverflowException), typeof(InvalidCastException));

                if (seconds <= byte.MaxValue)
                    Assert.Equal((byte)seconds, reader.GetByte(0));
                else
                    GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value whose scale has fractional digits
    // When the integer getters read it
    // Then the read fails
    [SnowflakeTheory]
    [InlineData("'12:34:56'::TIME(3)")]
    [InlineData("'12:34:56.123456789'::TIME(9)")]
    public async Task IntegersFailWhenTheScaleHasFractionalDigitsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetBoolean reads it
    // Then it is true when the seconds since midnight start with 1, and the previous driver's Arrow conversion throws
    [SnowflakeTheory]
    [InlineData("'00:00:01'::TIME(0)", true)]
    [InlineData("'00:00:00'::TIME(0)", false)]
    [InlineData("'12:34:56.123'::TIME(3)", false)]
    public async Task GetBooleanReadsTheFirstDigitOfTheSecondsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (OldArrowConversions)
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            else
                Assert.Equal(expected, reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetChar reads it
    // Then the previous driver's JSON conversion returns the first character of GetString, and every other read fails
    [SnowflakeTheory]
    [InlineData("'00:00:01'::TIME(0)", '1')]
    [InlineData("'12:34:56.123'::TIME(3)", '4')]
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

    // Given a TIME value and the de-DE culture
    // When GetString and GetTextReader read it
    // Then the text is the time of day with the column scale's fractional digits, the previous driver's JSON text is the seconds and its Arrow text is the de-DE DateTime
    [SnowflakeTheory]
    [MemberData(nameof(Times))]
    public async Task GetStringIsTheTimeOfDayAsync(string sql, string time, string jsonSeconds, string text)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var expected = ExpectedText(time, jsonSeconds, text);
            Assert.Equal(expected, reader.GetString(0));
            Assert.Equal(expected, reader.GetTextReader(0).ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value and the de-DE culture
    // When GetBytes and GetStream read it
    // Then the bytes are the GetString text in UTF-8, and in ASCII for the previous driver's Arrow conversion
    [SnowflakeTheory]
    [InlineData("'12:34:56'::TIME(0)", "12:34:56", "45296", "12:34:56")]
    [InlineData("'12:34:56.123456789'::TIME(9)", "12:34:56.1234567", "45296.123456789", "12:34:56.123456789")]
    public async Task GetBytesFollowTheStringAsync(string sql, string time, string jsonSeconds, string text)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            var expected = ExpectedText(time, jsonSeconds, text);
            var bytes = OldArrowConversions ? Encoding.ASCII.GetBytes(expected) : Encoding.UTF8.GetBytes(expected);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value and the de-DE culture
    // When GetChars reads it
    // Then the characters are the GetString text
    [SnowflakeTheory]
    [InlineData("'12:34:56'::TIME(0)", "12:34:56", "45296", "12:34:56")]
    [InlineData("'12:34:56.123456789'::TIME(9)", "12:34:56.1234567", "45296.123456789", "12:34:56.123456789")]
    public async Task GetCharsFollowTheStringAsync(string sql, string time, string jsonSeconds, string text)
    {
        await OnRowInCultureAsync("de-DE", sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, ExpectedText(time, jsonSeconds, text));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetFieldValue reads it
    // Then DateTime and object match GetValue, and TimeSpan, long and string throw InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        var expected = new DateTime(1970, 1, 1, 12, 34, 56, DateTimeKind.Unspecified);
        await GetterMatrix.OnRowAsync(_fixture, _output, "'12:34:56'::TIME(0)", reader =>
        {
            Assert.Equal(expected, reader.GetFieldValue<DateTime>(0));
            Assert.Equal(expected, Assert.IsType<DateTime>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<TimeSpan>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetGuid reads it
    // Then the read fails
    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "'12:34:56'::TIME(0)", reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a TIME value
    // When GetArray, GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("'12:34:56'::TIME(0)")]
    [InlineData("NULL::TIME")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL TIME value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::TIME", reader =>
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

    private static TimeSpan ReadTimeSpan(DbDataReader reader) => reader is OldSnowflakeDbDataReader old
        ? old.GetTimeSpan(0)
        : Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);

    private static string ExpectedText(string time, string jsonSeconds, string text)
    {
        if (BehaviorDifference.NewDriverOnly("BD#time-get-string-time-of-day") && !OldConversionsFlag.IsEnabled)
            return text;

        return ResultFormatLane.IsJson
            ? jsonSeconds
            : (Midnight + TimeSpan.Parse(time, CultureInfo.InvariantCulture)).ToString("dd.MM.yyyy HH:mm:ss", CultureInfo.InvariantCulture);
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
public sealed class TimeGetterMatrixTest : TimeGetterMatrixTestBase
{
    public TimeGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class TimeGetterMatrixOldConversionsTest : TimeGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public TimeGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
