extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class VariantGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;
    private const string NestedObjectSql = "PARSE_JSON('{\"a\":1,\"b\":[1,2,{\"c\":\"x\"}]}')";
    private const string NestedObjectText = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    {\n      \"c\": \"x\"\n    }\n  ]\n}";
    private const string UnicodeContentSql = "PARSE_JSON('{\"greeting\":\"zażółć\",\"emoji\":\"😀\"}')";
    private const string UnicodeContentText = "{\n  \"emoji\": \"😀\",\n  \"greeting\": \"zażółć\"\n}";
    private const string UnicodeKeysSql = "PARSE_JSON('{\"名前\":\"テスト\"}')";
    private const string UnicodeKeysText = "{\n  \"名前\": \"テスト\"\n}";
    private const string DeeplyNestedSql = "PARSE_JSON('{\"a\":{\"b\":{\"c\":{\"d\":[1,[2,[3]]]}}}}')";
    private const string DeeplyNestedText =
        "{\n  \"a\": {\n    \"b\": {\n      \"c\": {\n        \"d\": [\n          1,\n          [\n            2,\n            [\n              3\n            ]\n          ]\n        ]\n      }\n    }\n  }\n}";
    private const string ThirtyTwoDigitsSql = "TO_VARIANT(12345678901234567890123456789012)";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected VariantGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    /// <summary>The previous driver's Arrow conversion: the old driver, or the new driver with the flag on, reading an Arrow result.</summary>
    private static bool OldArrowConversions => !ResultFormatLane.IsJson && OldConversions;

    private static bool OldConversions =>
        !BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") || OldConversionsFlag.IsEnabled;

    /// <summary>The previous driver's Arrow conversion of GetDateTime, which parses the text with the current culture.</summary>
    private static bool OldArrowDateTime =>
        !ResultFormatLane.IsJson
        && (!BehaviorDifference.NewDriverOnly("BD#variant-get-date-time-throws") || OldConversionsFlag.IsEnabled);

    [SnowflakeFact]
    public async Task MetadataIsVariantAsync()
    {
        // Given a VARIANT column named V
        // When its metadata is read
        await OnRowAsync("TO_VARIANT(123) AS V", reader =>
        {
            // Then the field type is string, the Snowflake type name is VARIANT, and the schema table describes the column
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("V", reader.GetName(0));
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("VARIANT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("V", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(16_777_216, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
            Assert.Equal((int)SFDataType.VARIANT, Assert.IsType<int>(column[SchemaTableColumn.ProviderType]));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT(123)", "123")]
    [InlineData("TO_VARIANT(1.5)", "1.5")]
    [InlineData("TO_VARIANT('abc')", "\"abc\"")]
    [InlineData("TO_VARIANT(TRUE)", "true")]
    [InlineData(NestedObjectSql, NestedObjectText)]
    [InlineData("PARSE_JSON('[1,null,3]')", "[\n  1,\n  null,\n  3\n]")]
    [InlineData("TO_VARIANT(ARRAY_CONSTRUCT(1,NULL,3))", "[\n  1,\n  undefined,\n  3\n]")]
    [InlineData("PARSE_JSON('{}')", "{}")]
    [InlineData("PARSE_JSON('[]')", "[]")]
    [InlineData(UnicodeContentSql, UnicodeContentText)]
    [InlineData(UnicodeKeysSql, UnicodeKeysText)]
    [InlineData(DeeplyNestedSql, DeeplyNestedText)]
    [InlineData("PARSE_JSON('null')", "null")]
    [InlineData("TO_VARIANT(1.5::FLOAT)", "1.500000000000000e+00")]
    [InlineData("TO_VARIANT('2024-01-02'::DATE)", "\"2024-01-02\"")]
    [InlineData("TO_VARIANT('2024-01-02 03:04:05'::TIMESTAMP_NTZ)", "\"2024-01-02 03:04:05.000\"")]
    public async Task TextGettersReturnTheServerJsonTextAsync(string sql, string expected)
    {
        // Given a VARIANT value
        // When GetValue, GetString, GetTextReader and GetFieldValue read it
        await OnRowAsync(sql, reader =>
        {
            // Then each returns the server's JSON text: pretty-printed, keys sorted, a string with its quotes, and an undefined array element as undefined
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, reader.GetString(0));
            Assert.Equal(expected, reader.GetTextReader(0).ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task JsonNullIsTextAndSqlNullIsDbNullAsync()
    {
        // Given a JSON null and a SQL NULL in VARIANT columns
        // When the row is read
        await OnRowAsync("PARSE_JSON('null'), NULL::VARIANT", reader =>
        {
            // Then the JSON null is the text null and the SQL NULL is DBNull
            Assert.False(reader.IsDBNull(0));
            Assert.Equal("null", Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal("null", reader.GetString(0));
            Assert.True(reader.IsDBNull(1));
            Assert.Same(DBNull.Value, reader.GetValue(1));
            Assert.Null(reader.GetString(1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT(123)", "123")]
    [InlineData("TO_VARIANT('abc')", "\"abc\"")]
    [InlineData(NestedObjectSql, NestedObjectText)]
    [InlineData(UnicodeContentSql, UnicodeContentText)]
    [InlineData(UnicodeKeysSql, UnicodeKeysText)]
    public async Task GetCharsAreTheTextAsync(string sql, string text)
    {
        // Given a VARIANT value
        // When GetChars reads it
        await OnRowAsync(sql, reader =>
        {
            // Then the characters are the GetString text, for every window
            GetterMatrix.AssertChars(reader, 0, text);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT(123)", "123")]
    [InlineData("TO_VARIANT('abc')", "\"abc\"")]
    [InlineData(NestedObjectSql, NestedObjectText)]
    [InlineData(UnicodeContentSql, UnicodeContentText)]
    [InlineData(UnicodeKeysSql, UnicodeKeysText)]
    public async Task GetBytesAreUtf8ExceptOnTheOldArrowConversionAsync(string sql, string text)
    {
        // Given a VARIANT value
        // When GetBytes and GetStream read it
        await OnRowAsync(sql, reader =>
        {
            // Then the bytes are the UTF-8 of the text, and the previous driver's Arrow conversion replaces each character outside ASCII with ?
            var oldArrowBytes = !ResultFormatLane.IsJson
                && (!BehaviorDifference.NewDriverOnly("BD#text-get-bytes-utf8") || OldConversionsFlag.IsEnabled);
            var bytes = oldArrowBytes ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharOfOneCharacterTextAsync()
    {
        // Given a VARIANT value whose text is one character
        // When GetChar reads it
        await OnRowAsync("TO_VARIANT(1), TO_VARIANT(0), TO_VARIANT(2.0)", reader =>
        {
            // Then the value is that character
            Assert.Equal('1', reader.GetChar(0));
            Assert.Equal('0', reader.GetChar(1));
            Assert.Equal('2', reader.GetChar(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetCharOfLongerTextIsTheFirstCharacterOnlyInOldModeAsync()
    {
        // Given a VARIANT value whose text is longer than one character
        // When GetChar reads it
        await OnRowAsync("TO_VARIANT(123), TO_VARIANT('abc'), PARSE_JSON('{}'), " + UnicodeContentSql + ", PARSE_JSON('null')", reader =>
        {
            // Then default mode throws error 270003, and the previous driver returns the first character of the text
            if (BehaviorDifference.NewDriverOnly("BD#text-get-char-one-unit") && !OldConversionsFlag.IsEnabled)
            {
                for (var i = 0; i < 5; i++)
                    Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(i)).ErrorCode);
            }
            else
            {
                Assert.Equal('1', reader.GetChar(0));
                Assert.Equal('"', reader.GetChar(1));
                Assert.Equal('{', reader.GetChar(2));
                Assert.Equal('{', reader.GetChar(3));
                Assert.Equal('n', reader.GetChar(4));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBooleanReadsTokensInDefaultModeAndTheFirstCharacterOnOldJsonAsync()
    {
        // Given a VARIANT value
        var cases = new (string Sql, string Outcome, bool OldJson)[]
        {
            ("TO_VARIANT(TRUE)", "true", true),
            ("TO_VARIANT(FALSE)", "false", false),
            ("TO_VARIANT(1)", "true", true),
            ("TO_VARIANT(0)", "false", false),
            ("TO_VARIANT(123)", "fail", true),
            ("TO_VARIANT(1.5)", "fail", true),
            ("TO_VARIANT('abc')", "fail", false),
            ("TO_VARIANT('true')", "fail", false),
            ("PARSE_JSON('null')", "fail", false),
            (NestedObjectSql, "fail", false),
        };

        // When GetBoolean reads it
        await OnRowAsync(string.Join(", ", cases.Select(static item => item.Sql)), reader =>
        {
            // Then default mode reads a Snowflake boolean token and rejects other text, the previous driver's JSON conversion reads the first character, and its Arrow conversion throws
            for (var i = 0; i < cases.Length; i++)
            {
                var ordinal = i;
                var item = cases[i];
                var newDriver = item.Outcome == "fail"
                    ? BehaviorDifference.NewDriverOnly("BD#text-get-boolean-tokens")
                    : BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats");
                if (ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled))
                    Assert.Equal(item.OldJson, reader.GetBoolean(ordinal));
                else if (!newDriver)
                    Assert.Throws<InvalidCastException>(() => reader.GetBoolean(ordinal));
                else if (item.Outcome == "fail")
                    Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(ordinal)).ErrorCode);
                else
                    Assert.Equal(item.Outcome == "true", reader.GetBoolean(ordinal));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT(0)", 0)]
    [InlineData("TO_VARIANT(1)", 1)]
    [InlineData("TO_VARIANT(123)", 123)]
    [InlineData("TO_VARIANT(255)", 255)]
    [InlineData("TO_VARIANT(2.0)", 2)]
    public async Task IntegerGettersReadAPlainIntegerAsync(string sql, int expected)
    {
        // Given a VARIANT integer from 0 to 255
        // When the integer getters and GetDecimal read it
        await OnRowAsync(sql, reader =>
        {
            // Then each returns the number, and the old driver's Arrow result rejects GetByte
            Assert.Equal((short)expected, reader.GetInt16(0));
            Assert.Equal(expected, reader.GetInt32(0));
            Assert.Equal((long)expected, reader.GetInt64(0));
            Assert.Equal((decimal)expected, reader.GetDecimal(0));
            if (!ResultFormatLane.IsJson && !BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats"))
                Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
            else
                Assert.Equal((byte)expected, reader.GetByte(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task IntegerGettersFailOutsideTheirRangeAsync()
    {
        // Given VARIANT integers outside the range of a narrower getter
        // When the getters read them
        await OnRowAsync("TO_VARIANT(-42), TO_VARIANT(256), TO_VARIANT(40000), TO_VARIANT(3000000000), " + ThirtyTwoDigitsSql, reader =>
        {
            // Then the getter that fits returns the number and the narrower one fails
            Assert.Equal(-42, reader.GetInt32(0));
            Assert.Equal((short)256, reader.GetInt16(1));
            Assert.Equal(40000, reader.GetInt32(2));
            Assert.Equal(3_000_000_000L, reader.GetInt64(3));

            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(1), typeof(OverflowException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(2), typeof(OverflowException), typeof(OverflowException));
            GetterMatrix.AssertFails(() => reader.GetInt32(3), typeof(OverflowException), typeof(OverflowException));
            GetterMatrix.AssertFails(() => reader.GetInt64(4), typeof(OverflowException), typeof(OverflowException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(4), typeof(OverflowException), typeof(OverflowException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ExponentIntegersParseOnTheNewDriverAsync()
    {
        // Given a VARIANT FLOAT whose text is an integer written with an exponent
        // When the integer getters read it
        await OnRowAsync("TO_VARIANT(1e15::FLOAT), TO_VARIANT(-0.0::FLOAT)", reader =>
        {
            // Then the new driver returns the integer, and the old driver rejects the exponent
            if (BehaviorDifference.NewDriverOnly("BD#text-integer-getters-exact-or-fail"))
            {
                Assert.Equal(1_000_000_000_000_000L, reader.GetInt64(0));
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt32(0)).ErrorCode);
                Assert.Equal((byte)0, reader.GetByte(1));
                Assert.Equal((short)0, reader.GetInt16(1));
                Assert.Equal(0, reader.GetInt32(1));
                Assert.Equal(0L, reader.GetInt64(1));
            }
            else
            {
                Assert.Throws<FormatException>(() => reader.GetInt64(0));
                Assert.Throws<FormatException>(() => reader.GetInt32(1));
                Assert.Throws<FormatException>(() => reader.GetInt64(1));
                if (ResultFormatLane.IsJson)
                    Assert.Throws<FormatException>(() => reader.GetByte(1));
                else
                    Assert.Throws<InvalidCastException>(() => reader.GetByte(1));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT(1.5)")]
    [InlineData("TO_VARIANT('abc')")]
    [InlineData("TO_VARIANT(TRUE)")]
    [InlineData("PARSE_JSON('null')")]
    [InlineData("PARSE_JSON('{}')")]
    public async Task IntegerGettersFailOnTextThatIsNotAnIntegerAsync(string sql)
    {
        // Given a VARIANT value that is not an integer
        // When the integer getters read it
        await OnRowAsync(sql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task FractionalGettersReadAPlainNumberAsync()
    {
        // Given a VARIANT number without an exponent
        // When GetDecimal, GetDouble and GetFloat read it
        await OnRowAsync("TO_VARIANT(1.5), TO_VARIANT(1234567.25), TO_VARIANT(-42)", reader =>
        {
            // Then each returns the number
            Assert.Equal(1.5m, reader.GetDecimal(0));
            Assert.Equal(1.5d, reader.GetDouble(0));
            Assert.Equal(1.5f, reader.GetFloat(0));
            Assert.Equal(1_234_567.25m, reader.GetDecimal(1));
            Assert.Equal(1_234_567.25d, reader.GetDouble(1));
            Assert.Equal(1_234_567.25f, reader.GetFloat(1));
            Assert.Equal(-42m, reader.GetDecimal(2));
            Assert.Equal(-42d, reader.GetDouble(2));
            Assert.Equal(-42f, reader.GetFloat(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task DoubleAndFloatReadAnExponentAsync()
    {
        // Given a VARIANT FLOAT, whose text has an exponent
        // When GetDouble and GetFloat read it
        await OnRowAsync("TO_VARIANT(1.5::FLOAT), TO_VARIANT(0.1::FLOAT), TO_VARIANT(1e15::FLOAT), " + ThirtyTwoDigitsSql, reader =>
        {
            // Then each returns the number
            Assert.Equal(1.5d, reader.GetDouble(0));
            Assert.Equal(1.5f, reader.GetFloat(0));
            Assert.Equal(0.1d, reader.GetDouble(1));
            Assert.Equal(0.1f, reader.GetFloat(1));
            Assert.Equal(1e15d, reader.GetDouble(2));
            Assert.Equal(1e15f, reader.GetFloat(2));
            Assert.Equal(1.2345678901234567E+31, reader.GetDouble(3));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task DecimalExponentsParseOnTheNewDriverAsync()
    {
        // Given a VARIANT FLOAT, whose text has an exponent
        // When GetDecimal reads it
        await OnRowAsync("TO_VARIANT(1.5::FLOAT), TO_VARIANT(0.1::FLOAT), TO_VARIANT(1e15::FLOAT)", reader =>
        {
            // Then the new driver returns the number, and the old driver rejects the exponent
            if (BehaviorDifference.NewDriverOnly("BD#text-decimal-parse"))
            {
                Assert.Equal(1.5m, reader.GetDecimal(0));
                Assert.Equal(0.1m, reader.GetDecimal(1));
                Assert.Equal(1_000_000_000_000_000m, reader.GetDecimal(2));
            }
            else
            {
                Assert.Throws<FormatException>(() => reader.GetDecimal(0));
                Assert.Throws<FormatException>(() => reader.GetDecimal(1));
                Assert.Throws<FormatException>(() => reader.GetDecimal(2));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT('abc')")]
    [InlineData("TO_VARIANT('1')")]
    [InlineData("TO_VARIANT(TRUE)")]
    [InlineData("PARSE_JSON('null')")]
    [InlineData("PARSE_JSON('{}')")]
    public async Task FractionalGettersFailOnTextThatIsNotANumberAsync(string sql)
    {
        // Given a VARIANT value that is not a number
        // When GetDecimal, GetDouble and GetFloat read it
        await OnRowAsync(sql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task AFiniteValueOutsideTheFloatRangeFailsGetFloatInDefaultModeAsync()
    {
        // Given a VARIANT FLOAT outside the float range
        // When GetDouble and GetFloat read it
        await OnRowAsync("TO_VARIANT(1e40::FLOAT)", reader =>
        {
            // Then GetDouble returns the number, and GetFloat throws error 270003 in default mode and returns positive infinity in old mode
            Assert.Equal(1e40d, reader.GetDouble(0));
            if (BehaviorDifference.NewDriverOnly("BD#text-get-float-finite-or-fail") && !OldConversionsFlag.IsEnabled)
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetFloat(0)).ErrorCode);
            else
                Assert.True(float.IsPositiveInfinity(reader.GetFloat(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NegativeZeroKeepsItsSignAsync()
    {
        const string text = "-0.000000000000000e+00";

        // Given a VARIANT FLOAT negative zero
        // When GetDouble and GetFloat read it
        await OnRowAsync("TO_VARIANT(-0.0::FLOAT)", reader =>
        {
            // Then default mode returns negative zero on every framework, and old mode returns what the framework parser returns
            var everyFramework = BehaviorDifference.NewDriverOnly("BD#text-negative-zero-keeps-sign") && !OldConversionsFlag.IsEnabled;
            var expectedDouble = everyFramework ? -0.0d : double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
            var expectedSingle = everyFramework ? -0.0f : float.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
            Assert.Equal(BitConverter.GetBytes(expectedDouble), BitConverter.GetBytes(reader.GetDouble(0)));
            Assert.Equal(BitConverter.GetBytes(expectedSingle), BitConverter.GetBytes(reader.GetFloat(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetGuidParsesThirtyTwoDigitsAsync()
    {
        // Given a VARIANT integer of 32 digits
        // When GetGuid reads it
        await OnRowAsync(ThirtyTwoDigitsSql, reader =>
        {
            // Then the value is the GUID with those hexadecimal digits
            Assert.Equal(new Guid("12345678-9012-3456-7890-123456789012"), reader.GetGuid(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT('f47ac10b-58cc-4372-a567-0e02b2c3d479')")]
    [InlineData("TO_VARIANT(123)")]
    [InlineData(NestedObjectSql)]
    public async Task GetGuidFailsOnOtherTextAsync(string sql)
    {
        // Given a VARIANT value that is not 32 digits, including a JSON string holding a GUID
        // When GetGuid reads it
        await OnRowAsync(sql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetDateTimeFailsInDefaultModeAndParsesTheTextOnOldArrowAsync()
    {
        // Given VARIANT numbers whose text DateTime.Parse reads as a day and month
        // When GetDateTime reads them in the invariant culture
        await OnRowInCultureAsync(CultureInfo.InvariantCulture.Name, "TO_VARIANT(1.5), TO_VARIANT(12.5)", reader =>
        {
            // Then default mode throws error 270003, the previous driver's JSON conversion throws error 270003, and its Arrow conversion returns that day in the current year
            var year = DateTime.Today.Year;
            if (OldArrowDateTime)
            {
                AssertUnspecified(new DateTime(year, 1, 5), reader.GetDateTime(0));
                AssertUnspecified(new DateTime(year, 12, 5), reader.GetDateTime(1));
            }
            else
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(1), InvalidDataConversion);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT('2024-01-02'::DATE)")]
    [InlineData("TO_VARIANT(123)")]
    [InlineData(NestedObjectSql)]
    public async Task GetDateTimeFailsOnTextThatIsNotADateAsync(string sql)
    {
        // Given a VARIANT value that DateTime.Parse rejects, including a JSON string holding a date
        // When GetDateTime reads it
        await OnRowAsync(sql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task OnlyTheOldArrowConversionReadsTheCurrentCultureAsync()
    {
        // Given VARIANT numbers and the de-DE culture
        // When GetDecimal, GetDouble, GetFloat and GetDateTime read them
        await OnRowInCultureAsync("de-DE", "TO_VARIANT(1.5), TO_VARIANT(12.5), TO_VARIANT(1.5::FLOAT)", reader =>
        {
            // Then default mode and the previous driver's JSON conversion ignore the culture, and its Arrow conversion reads . as a group separator
            if (OldArrowConversions)
            {
                Assert.Equal(15m, reader.GetDecimal(0));
                Assert.Equal(15d, reader.GetDouble(0));
                Assert.Equal(15f, reader.GetFloat(0));
                Assert.Equal(125m, reader.GetDecimal(1));
                Assert.Equal(1_500_000_000_000_000d, reader.GetDouble(2));
            }
            else
            {
                Assert.Equal(1.5m, reader.GetDecimal(0));
                Assert.Equal(1.5d, reader.GetDouble(0));
                Assert.Equal(1.5f, reader.GetFloat(0));
                Assert.Equal(12.5m, reader.GetDecimal(1));
                Assert.Equal(1.5d, reader.GetDouble(2));
            }

            var year = DateTime.Today.Year;
            if (OldArrowDateTime)
            {
                AssertUnspecified(new DateTime(year, 5, 1), reader.GetDateTime(0));
                AssertUnspecified(new DateTime(year, 5, 12), reader.GetDateTime(1));
            }
            else
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(0), InvalidDataConversion);
                GetterMatrix.AssertSnowflakeError(() => reader.GetDateTime(1), InvalidDataConversion);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("TO_VARIANT('01:02:03')")]
    [InlineData("TO_VARIANT(123)")]
    public async Task GetTimeSpanFailsAsync(string sql)
    {
        // Given a VARIANT value
        // When GetTimeSpan reads it
        await OnRowAsync(sql, reader =>
        {
            // Then both drivers throw error 270003
            GetterMatrix.AssertSnowflakeError(() => ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("PARSE_JSON('[1,2]')")]
    [InlineData(NestedObjectSql)]
    [InlineData("NULL::VARIANT")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        // Given a VARIANT value
        // When GetArray, GetMap and GetObject read it
        await OnRowAsync(sql, reader =>
        {
            // Then both drivers throw error 270062
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        // Given a NULL VARIANT value
        // When the row is read
        await OnRowAsync("NULL::VARIANT", reader =>
        {
            // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(string.Empty, reader.GetTextReader(0).ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            AssertNullCopyGetters(reader);

            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    private static void AssertNullCopyGetters(DbDataReader reader)
    {
        var newDriver = BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw");
        if (!ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled))
        {
            Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
            using var stream = reader.GetStream(0);
            Assert.Equal(-1, stream.ReadByte());
        }
        else if (newDriver)
        {
            GetterMatrix.AssertSnowflakeError(() => reader.GetBytes(0, 0, null, 0, 0), InvalidDataConversion);
            GetterMatrix.AssertSnowflakeError(() => reader.GetChars(0, 0, null, 0, 0), InvalidDataConversion);
            GetterMatrix.AssertSnowflakeError(() => reader.GetStream(0), InvalidDataConversion);
        }
        else
        {
            Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
        }
    }

    private static void AssertUnspecified(DateTime expected, DateTime actual)
    {
        Assert.Equal(expected, actual);
        Assert.Equal(DateTimeKind.Unspecified, actual.Kind);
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

    private Task OnRowAsync(string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowAsync(_fixture, _output, selectList, assert, cancellationToken);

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
public sealed class VariantGetterMatrixTest : VariantGetterMatrixTestBase
{
    public VariantGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class VariantGetterMatrixOldConversionsTest : VariantGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public VariantGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
