extern alias OldDriver;
using System.Data;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using OldSFDataType = OldDriver::Snowflake.Data.Core.SFDataType;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class ArrayGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int MultiChunkRowCount = 200_000;
    private const string OneTwoThree = "[\n  1,\n  2,\n  3\n]";
    private const string UndefinedElement = "[\n  1,\n  undefined,\n  3\n]";
    private const string JsonNullElement = "[\n  1,\n  null,\n  3\n]";

    private static readonly (string Sql, string Text)[] ArrayCases =
    [
        ("ARRAY_CONSTRUCT(1, 2, 3)", OneTwoThree),
        ("[1, 2, 3]", OneTwoThree),
        ("ARRAY_CONSTRUCT()", "[]"),
        ("ARRAY_CONSTRUCT(1, NULL, 3)", UndefinedElement),
        ("PARSE_JSON('[1,null,3]')::ARRAY", JsonNullElement),
        ("ARRAY_CONSTRUCT(ARRAY_CONSTRUCT(1, 2), ARRAY_CONSTRUCT(3))", "[\n  [\n    1,\n    2\n  ],\n  [\n    3\n  ]\n]"),
        ("ARRAY_CONSTRUCT('zażółć', '😀')", "[\n  \"zażółć\",\n  \"😀\"\n]"),
        ("ARRAY_CONSTRUCT(1.5)", "[\n  1.5\n]"),
        ("ARRAY_CONSTRUCT('a')", "[\n  \"a\"\n]"),
    ];

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected ArrayGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    /// <summary>The previous driver's conversions, on either result format, return the first character of the text.</summary>
    private static bool OldCharConversion =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-char-one-unit");

    /// <summary>The previous driver's JSON conversion reads the first character of the text as a boolean.</summary>
    private static bool OldJsonBooleanConversion =>
        ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"));

    /// <summary>The previous driver's Arrow conversion copies bytes with each UTF-16 unit outside ASCII replaced by <c>?</c>.</summary>
    private static bool OldArrowBytesConversion =>
        !ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-bytes-utf8"));

    public static TheoryData<string, string> Arrays()
    {
        var data = new TheoryData<string, string>();
        foreach (var (sql, text) in ArrayCases)
            data.Add(sql, text);
        return data;
    }

    public static TheoryData<string> ArrayLiterals()
    {
        var data = new TheoryData<string>();
        foreach (var (sql, _) in ArrayCases)
            data.Add(sql);
        return data;
    }

    [SnowflakeFact]
    public async Task MetadataIsArrayAsync()
    {
        // Given a semi-structured ARRAY column named A
        // When its metadata is read
        await GetterMatrix.OnRowAsync(_fixture, _output, "ARRAY_CONSTRUCT(1, 2, 3) AS A", reader =>
        {
            // Then the field type is string, the Snowflake type name is ARRAY, and the schema table describes the column
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("A", reader.GetName(0));
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("ARRAY", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("A", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(16_777_216, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            var providerType = Assert.IsType<int>(column[SchemaTableColumn.ProviderType]);
            var providerTypeName = TestDriver.Current == TestDriver.Kind.Old
                ? ((OldSFDataType)providerType).ToString()
                : ((SFDataType)providerType).ToString();
            Assert.Equal("ARRAY", providerTypeName);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Arrays))]
    public async Task ValueAndTextGettersAreTheJsonTextAsync(string sql, string text)
    {
        // Given a semi-structured ARRAY value
        // When GetValue, the indexers, GetString, GetTextReader and GetFieldValue read it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql + " AS A", reader =>
        {
            // Then each returns the server's JSON text unchanged
            Assert.Equal("ARRAY", reader.GetDataTypeName(0));
            Assert.Equal(text, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(text, Assert.IsType<string>(reader[0]));
            Assert.Equal(text, Assert.IsType<string>(reader["A"]));
            Assert.Equal(text, reader.GetString(0));
            using (var textReader = reader.GetTextReader(0))
                Assert.Equal(text, textReader.ReadToEnd());
            Assert.Equal(text, reader.GetFieldValue<string>(0));
            Assert.Equal(text, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task SqlNullElementPrintsAsUndefinedAndJsonNullAsNullAsync()
    {
        // Given an ARRAY built from a SQL NULL element and one parsed from a JSON null element
        // When GetString reads them
        await GetterMatrix.OnRowAsync(_fixture, _output, "ARRAY_CONSTRUCT(1, NULL, 3), PARSE_JSON('[1,null,3]')::ARRAY", reader =>
        {
            // Then the SQL NULL element prints as undefined and the JSON null element prints as null
            Assert.Equal(UndefinedElement, reader.GetString(0));
            Assert.Equal(JsonNullElement, reader.GetString(1));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ArrayLiterals))]
    public async Task GetCharIsTheOpeningBracketOnlyInOldModeAsync(string sql)
    {
        // Given a semi-structured ARRAY value
        // When GetChar reads it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then the previous driver's conversions return the opening bracket, and default mode throws error 270003
            if (OldCharConversion)
            {
                Assert.Equal('[', reader.GetChar(0));
            }
            else
            {
                GetterMatrix.AssertSnowflakeError(() => reader.GetChar(0), InvalidDataConversion);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ArrayLiterals))]
    public async Task GetBooleanIsFalseOnlyForTheOldJsonConversionAsync(string sql)
    {
        // Given a semi-structured ARRAY value
        // When GetBoolean reads it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then the previous driver's JSON conversion returns false, its Arrow conversion throws, and default mode throws error 270003
            if (OldJsonBooleanConversion)
                Assert.False(reader.GetBoolean(0));
            else if (BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"))
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
            else
                GetterMatrix.AssertSnowflakeError(() => reader.GetBoolean(0), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ArrayLiterals))]
    public async Task NumericGettersFailAsync(string sql)
    {
        // Given a semi-structured ARRAY value
        // When GetByte, GetInt16, GetInt32, GetInt64, GetDecimal, GetDouble and GetFloat read it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then every read fails
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ArrayLiterals))]
    public async Task GuidDateTimeAndTimeSpanGettersFailAsync(string sql)
    {
        // Given a semi-structured ARRAY value
        // When GetGuid, GetDateTime and GetTimeSpan read it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then every read fails, and GetTimeSpan throws error 270003 on both drivers
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetStringIgnoresTheCurrentCultureAndNumericAndDateTimeGettersStillFailAsync()
    {
        // Given a semi-structured ARRAY value with the de-DE culture current
        // When GetString, the numeric getters and GetDateTime read it
        await GetterMatrix.OnRowInCultureAsync(_fixture, _output, "de-DE", "ARRAY_CONSTRUCT(1.5)", reader =>
        {
            // Then the text keeps the server's decimal point, and the numeric getters and GetDateTime still fail
            Assert.Equal("[\n  1.5\n]", reader.GetString(0));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Arrays))]
    public async Task GetBytesAreUtf8ExceptTheOldArrowConversionAsync(string sql, string text)
    {
        // Given a semi-structured ARRAY value
        // When GetBytes and GetStream read it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then the bytes are the UTF-8 of the JSON text, except the previous driver's Arrow conversion, which writes ? for each UTF-16 unit outside ASCII
            GetterMatrix.AssertBytes(reader, 0, OldArrowBytesConversion ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Arrays))]
    public async Task GetCharsAreTheJsonTextAsync(string sql, string text)
    {
        // Given a semi-structured ARRAY value
        // When GetChars reads it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then the characters are the JSON text
            GetterMatrix.AssertChars(reader, 0, text);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("ARRAY_CONSTRUCT(1, 2, 3)", OneTwoThree)]
    [InlineData("ARRAY_CONSTRUCT()", "[]")]
    [InlineData("ARRAY_CONSTRUCT('zażółć', '日本', '😀')", "[\n  \"zażółć\",\n  \"日本\",\n  \"😀\"\n]")]
    public async Task GetBytesAndGetCharsCopyEveryWindowAsync(string sql, string text)
    {
        // Given a semi-structured ARRAY value, ASCII or with characters of two, three and four UTF-8 bytes
        // When GetBytes copies it from every byte offset and GetChars from every char offset into a partial buffer at buffer offset 1
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then each call copies the part that fits and leaves the rest of the buffer untouched; byte windows start and end inside
            // multi-byte UTF-8 characters, and the previous driver's Arrow conversion copies its bytes with ? for each UTF-16 unit outside ASCII
            GetterMatrix.AssertByteWindows(reader, 0, OldArrowBytesConversion ? Encoding.ASCII.GetBytes(text) : Encoding.UTF8.GetBytes(text));
            GetterMatrix.AssertCharWindows(reader, 0, text);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        // Given a semi-structured ARRAY value
        // When GetFieldValue reads it
        await GetterMatrix.OnRowAsync(_fixture, _output, "ARRAY_CONSTRUCT(1, 2, 3)", reader =>
        {
            // Then string and object return the JSON text, and every other T throws InvalidCastException
            Assert.Equal(OneTwoThree, reader.GetFieldValue<string>(0));
            Assert.Equal(OneTwoThree, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<object[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("ARRAY_CONSTRUCT(1, 2, 3)")]
    [InlineData("ARRAY_CONSTRUCT()")]
    [InlineData("NULL::ARRAY")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        // Given a semi-structured ARRAY value or a NULL ARRAY
        // When GetArray, GetMap and GetObject read it
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            // Then both drivers throw error 270062, because the column has no nested fields
            GetterMatrix.AssertStructuredReadFails(
                () => GetterMatrix.ReadStructured(reader, static oldReader => oldReader.GetArray<int>(0), static newReader => newReader.GetArray<int>(0)),
                "when getting an array",
                "Method GetArray<System.Int32> can be used only for structured array or vector types");
            GetterMatrix.AssertStructuredReadFails(
                () => GetterMatrix.ReadStructured(reader, static oldReader => oldReader.GetMap<string, int>(0), static newReader => newReader.GetMap<string, int>(0)),
                "when getting a map",
                "Method GetMap<System.String, System.Int32> can be used only for structured map");
            GetterMatrix.AssertStructuredReadFails(
                () => GetterMatrix.ReadStructured(reader, static oldReader => oldReader.GetObject<object>(0), static newReader => newReader.GetObject<object>(0)),
                "when getting an object",
                "Method GetObject<System.Object> can be used only for structured object");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        // Given a NULL ARRAY value
        // When every getter reads it
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::ARRAY AS A", reader =>
        {
            // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty,
            // and every typed and copy getter fails or copies nothing as this mode defines
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("ARRAY", reader.GetDataTypeName(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["A"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            GetterMatrix.AssertTextNullCopies(reader);

            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task MixedRowReadsEachColumnAsync()
    {
        // Given a row that mixes ARRAY with NUMBER, TEXT and NULL ARRAY columns
        const string SelectList = "ARRAY_CONSTRUCT(1, 2, 3) AS A1, 42 AS N, 'abc' AS S, NULL::ARRAY AS A2, ARRAY_CONSTRUCT() AS A3";

        // When GetValues copies it and each column is read
        await GetterMatrix.OnRowAsync(_fixture, _output, SelectList, reader =>
        {
            // Then each ARRAY column reads its own JSON text, and the other columns keep their own types
            Assert.Equal(
                new[] { typeof(string), typeof(long), typeof(string), typeof(string), typeof(string) },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetFieldType).ToArray());
            Assert.Equal(
                new[] { "ARRAY", "FIXED", "TEXT", "ARRAY", "ARRAY" },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetDataTypeName).ToArray());

            var values = new object[5];
            Assert.Equal(5, reader.GetValues(values));
            Assert.Equal(new object[] { OneTwoThree, 42L, "abc", DBNull.Value, "[]" }, values);
            Assert.Equal(OneTwoThree, reader.GetString(0));
            Assert.Equal(42L, reader.GetInt64(1));
            Assert.Null(reader.GetString(3));
            GetterMatrix.AssertChars(reader, 4, "[]");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task TableColumnReadsAsTheLiteralDoesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = $"UD_ARRAY_MATRIX_{Guid.NewGuid():N}";
        using var connection = await GetterMatrix.OpenAsync(_fixture, _output, ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            // Given a temporary table with ARRAY values [1,2,3], [], [1,undefined,3] and NULL
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, A ARRAY)";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} (I, A) SELECT 1, ARRAY_CONSTRUCT(1, 2, 3) UNION ALL SELECT 2, ARRAY_CONSTRUCT() "
                + "UNION ALL SELECT 3, ARRAY_CONSTRUCT(1, NULL, 3) UNION ALL SELECT 4, NULL";
            Assert.Equal(4, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            // When each row is read
            command.CommandText = $"SELECT I, A FROM {tableName} ORDER BY I";
            using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then each value reads as the literal does
            Assert.Equal(typeof(string), reader.GetFieldType(1));
            Assert.Equal("ARRAY", reader.GetDataTypeName(1));
            foreach (var expected in new[] { OneTwoThree, "[]", UndefinedElement })
            {
                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                Assert.False(reader.IsDBNull(1));
                Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(1)));
                Assert.Equal(expected, reader.GetString(1));
                GetterMatrix.AssertChars(reader, 1, expected);
            }

            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.True(reader.IsDBNull(1));
            Assert.Same(DBNull.Value, reader.GetValue(1));
            Assert.Null(reader.GetString(1));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task BoundParametersReadAsTheLiteralDoesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await GetterMatrix.OpenAsync(_fixture, _output, ct).ConfigureAwait(false);

        // Given ARRAY values built from bound parameters
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT PARSE_JSON(?)::ARRAY AS PARSED, ARRAY_CONSTRUCT(?, ?) AS BUILT, PARSE_JSON(?)::ARRAY AS MISSING";
        AddParameter(command, "1", DbType.String, "[1,2,3]");
        AddParameter(command, "2", DbType.Int32, 7);
        AddParameter(command, "3", DbType.String, "zażółć");
        AddParameter(command, "4", DbType.String, DBNull.Value);

        // When SELECT reads them back
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then each value reads as the literal does, and a bound NULL is a NULL ARRAY
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(new[] { "ARRAY", "ARRAY", "ARRAY" }, Enumerable.Range(0, reader.FieldCount).Select(reader.GetDataTypeName).ToArray());
        Assert.Equal(OneTwoThree, reader.GetString(0));
        Assert.Equal("[\n  7,\n  \"zażółć\"\n]", reader.GetString(1));
        Assert.True(reader.IsDBNull(2));
        Assert.Null(reader.GetString(2));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task DataTableLoadTypesTheColumnAsStringAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await GetterMatrix.OpenAsync(_fixture, _output, ct).ConfigureAwait(false);

        // Given rows [1,2,3], NULL and [] read with DataTable.Load
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT I, A FROM (SELECT 1 AS I, ARRAY_CONSTRUCT(1, 2, 3) AS A UNION ALL SELECT 2, NULL "
            + "UNION ALL SELECT 3, ARRAY_CONSTRUCT()) ORDER BY I";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When the table is loaded
        var table = new DataTable();
        table.Load(reader);

        // Then the ARRAY column is typed string and holds the JSON text
        Assert.Equal(typeof(string), Assert.IsType<DataColumn>(table.Columns["A"]).DataType);
        Assert.Equal(new object[] { OneTwoThree, DBNull.Value, "[]" }, table.Rows.Cast<DataRow>().Select(static row => row["A"]).ToArray());
    }

    [SnowflakeFact]
    public async Task EveryRowOfAMultiChunkResultReadsItsValueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await GetterMatrix.OpenAsync(_fixture, _output, ct).ConfigureAwait(false);

        // Given 200,000 rows whose ARRAY holds the row id and the id plus one
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT id, ARRAY_CONSTRUCT(id, id + 1) AS A "
            + $"FROM (SELECT seq8() AS id FROM TABLE(GENERATOR(ROWCOUNT => {MultiChunkRowCount}))) ORDER BY id";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When every row is read
        var rows = 0L;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            // Then every chunk reads the exact JSON text of its row
            Assert.Equal(rows, reader.GetInt64(0));
            Assert.Equal(
                string.Format(CultureInfo.InvariantCulture, "[\n  {0},\n  {1}\n]", rows, rows + 1),
                reader.GetString(1));
            rows++;
        }

        Assert.Equal(MultiChunkRowCount, rows);
    }

    private static void AddParameter(DbCommand command, string name, DbType type, object value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = type;
        parameter.Value = value;
        command.Parameters.Add(parameter);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class ArrayGetterMatrixTest : ArrayGetterMatrixTestBase
{
    public ArrayGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class ArrayGetterMatrixOldConversionsTest : ArrayGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public ArrayGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
