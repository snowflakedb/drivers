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

public abstract class ObjectGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int LargeRowCount = 200000;
    private const string PlainSql = "OBJECT_CONSTRUCT('a', 1, 'b', 'x')";
    private const string PlainText = "{\n  \"a\": 1,\n  \"b\": \"x\"\n}";
    private const string EmptyText = "{}";
    private const string NestedText = "{\n  \"outer\": {\n    \"inner\": [\n      1,\n      2\n    ]\n  }\n}";
    private const string UnicodeKeysSql = "OBJECT_CONSTRUCT('zażółć', 'gęślą', '😀', 1)";
    private const string UnicodeKeysText = "{\n  \"zażółć\": \"gęślą\",\n  \"😀\": 1\n}";
    private const string KeptNullText = "{\n  \"a\": null,\n  \"b\": 1\n}";

    private static readonly (string Sql, string Text)[] Values =
    [
        (PlainSql, PlainText),
        ("OBJECT_CONSTRUCT()", EmptyText),
        ("PARSE_JSON('{}')::OBJECT", EmptyText),
        ("OBJECT_CONSTRUCT('outer', OBJECT_CONSTRUCT('inner', ARRAY_CONSTRUCT(1, 2)))", NestedText),
        (UnicodeKeysSql, UnicodeKeysText),
        ("OBJECT_CONSTRUCT_KEEP_NULL('a', NULL, 'b', 1)", KeptNullText),
        ("PARSE_JSON('{\"a\": null}')::OBJECT", "{\n  \"a\": null\n}"),
        ("OBJECT_CONSTRUCT('a', NULL, 'b', 1)", "{\n  \"b\": 1\n}"),
        ("OBJECT_CONSTRUCT('a', ARRAY_CONSTRUCT(1, NULL, 3))", "{\n  \"a\": [\n    1,\n    undefined,\n    3\n  ]\n}"),
    ];

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected ObjectGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    public static TheoryData<string, string> Objects
    {
        get
        {
            var data = new TheoryData<string, string>();
            foreach (var (sql, text) in Values)
                data.Add(sql, text);
            return data;
        }
    }

    public static TheoryData<string> ObjectExpressions
    {
        get
        {
            var data = new TheoryData<string>();
            foreach (var (sql, _) in Values)
                data.Add(sql);
            return data;
        }
    }

    // Old values apply on the old driver, and on the new driver while the old-conversions flag is on.
    private static bool OldCharApplies =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-char-one-unit");

    private static bool OldJsonBooleanApplies =>
        ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"));

    private static bool OldArrowBytesApply =>
        !ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-bytes-utf8"));

    [SnowflakeFact]
    public async Task MetadataIsObjectAsync()
    {
        // Given an OBJECT column named VAL
        // When its metadata is read
        await OnRowAsync(PlainSql + " AS VAL", reader =>
        {
            // Then the field type is string, the Snowflake type name is OBJECT, and the schema table describes the column
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("VAL", reader.GetName(0));
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("VAL", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(16777216, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            var providerType = Assert.IsType<int>(column[SchemaTableColumn.ProviderType]);
            var providerTypeName = TestDriver.Current == TestDriver.Kind.Old
                ? ((OldSFDataType)providerType).ToString()
                : ((SFDataType)providerType).ToString();
            Assert.Equal("OBJECT", providerTypeName);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Objects))]
    public async Task ValueAndStringGettersReturnTheJsonTextAsync(string sql, string expected)
    {
        // Given an OBJECT value
        // When GetValue, the indexers, GetString, GetTextReader and GetFieldValue<string|object> read it
        await OnRowAsync(sql + " AS VAL", reader =>
        {
            // Then each returns the server's pretty-printed JSON text
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<string>(reader[0]));
            Assert.Equal(expected, Assert.IsType<string>(reader["VAL"]));
            Assert.Equal(expected, reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(expected, text.ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ObjectExpressions))]
    public async Task GetFieldValueOfAnotherTypeThrowsInvalidCastAsync(string sql)
    {
        // Given an OBJECT value
        // When GetFieldValue reads it as a type other than string or object
        await OnRowAsync(sql, reader =>
        {
            // Then both drivers throw InvalidCastException, because GetFieldValue casts GetValue
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<decimal>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Objects))]
    public async Task GetCharsCopyTheJsonTextAsync(string sql, string expected)
    {
        // Given an OBJECT value
        // When GetChars copies it with a null buffer, a full buffer, offsets 1 and the end, and every window
        await OnRowAsync(sql, reader =>
        {
            // Then the characters are the JSON text
            GetterMatrix.AssertChars(reader, 0, expected);
            AssertCharWindows(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Objects))]
    public async Task GetBytesAreUtf8UnlessOldArrowReplacesNonAsciiAsync(string sql, string expected)
    {
        // Given an OBJECT value
        // When GetBytes and GetStream read it
        await OnRowAsync(sql, reader =>
        {
            // Then the bytes are the UTF-8 of the text, except where old values apply to an Arrow result, which replaces
            // every character outside ASCII with '?'
            var bytes = OldArrowBytesApply
                ? Encoding.ASCII.GetBytes(expected)
                : Encoding.UTF8.GetBytes(expected);
            GetterMatrix.AssertBytes(reader, 0, bytes);
            AssertByteWindows(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBytesOfUnicodeKeysAreLiteralBytesAsync()
    {
        // Given OBJECT values with characters outside ASCII
        // When GetBytes reads them
        await OnRowAsync(UnicodeKeysSql, reader =>
        {
            // Then the new driver's default is UTF-8 on both result formats, and old values on Arrow replace each UTF-16
            // unit outside ASCII with '?'
            byte[] utf8 =
            [
                0x7B, 0x0A, 0x20, 0x20, 0x22, 0x7A, 0x61, 0xC5, 0xBC, 0xC3, 0xB3, 0xC5, 0x82, 0xC4, 0x87, 0x22, 0x3A, 0x20,
                0x22, 0x67, 0xC4, 0x99, 0xC5, 0x9B, 0x6C, 0xC4, 0x85, 0x22, 0x2C, 0x0A, 0x20, 0x20, 0x22, 0xF0, 0x9F, 0x98,
                0x80, 0x22, 0x3A, 0x20, 0x31, 0x0A, 0x7D,
            ];
            byte[] ascii =
            [
                0x7B, 0x0A, 0x20, 0x20, 0x22, 0x7A, 0x61, 0x3F, 0x3F, 0x3F, 0x3F, 0x22, 0x3A, 0x20, 0x22, 0x67, 0x3F, 0x3F,
                0x6C, 0x3F, 0x22, 0x2C, 0x0A, 0x20, 0x20, 0x22, 0x3F, 0x3F, 0x22, 0x3A, 0x20, 0x31, 0x0A, 0x7D,
            ];
            var expected = OldArrowBytesApply ? ascii : utf8;
            GetterMatrix.AssertBytes(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ObjectExpressions))]
    public async Task GetCharIsTheOpeningBraceOnlyWithOldValuesAsync(string sql)
    {
        // Given an OBJECT value
        // When GetChar reads it
        await OnRowAsync(sql, reader =>
        {
            // Then old values return the opening brace on both result formats, and the new driver's default throws 270003
            if (OldCharApplies)
                Assert.Equal('{', reader.GetChar(0));
            else
                GetterMatrix.AssertSnowflakeError(() => reader.GetChar(0), 270003);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ObjectExpressions))]
    public async Task GetBooleanIsFalseOnlyForOldJsonAsync(string sql)
    {
        // Given an OBJECT value
        // When GetBoolean reads it
        await OnRowAsync(sql, reader =>
        {
            // Then old values on a JSON result return false because the first character is not 1, t or T; the old driver's
            // Arrow result throws InvalidCastException; the new driver otherwise throws 270003
            if (OldJsonBooleanApplies)
                Assert.False(reader.GetBoolean(0));
            else if (BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"))
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
            else
                GetterMatrix.AssertSnowflakeError(() => reader.GetBoolean(0), 270003);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(ObjectExpressions))]
    public async Task NumericGettersFailAsync(string sql)
    {
        // Given an OBJECT value
        // When a numeric getter reads it
        await OnRowAsync(sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception its parser raised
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
    [MemberData(nameof(ObjectExpressions))]
    public async Task GuidDateTimeAndTimeSpanGettersFailAsync(string sql)
    {
        // Given an OBJECT value
        // When GetGuid, GetDateTime and GetTimeSpan read it
        await OnRowAsync(sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception of each result format
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(PlainSql)]
    [InlineData("OBJECT_CONSTRUCT()")]
    [InlineData("NULL::OBJECT")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        // Given a semi-structured OBJECT value or a NULL OBJECT
        // When GetArray, GetMap and GetObject read it
        await OnRowAsync(sql, reader =>
        {
            // Then both drivers throw 270062, because the column has no structured field metadata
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
        // Given a NULL OBJECT value
        // When every getter reads it
        await OnRowAsync("NULL::OBJECT AS VAL", reader =>
        {
            // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty,
            // and every typed and copy getter fails or copies nothing as this mode defines
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["VAL"]);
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
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task MixedRowReadsEachColumnAsync()
    {
        // Given a row of OBJECT, NULL OBJECT, NUMBER and TEXT columns
        // When GetValues copies it and each column is read
        await OnRowAsync(PlainSql + " AS O1, NULL::OBJECT AS O2, 42 AS N, 'abc' AS S, OBJECT_CONSTRUCT() AS O3", reader =>
        {
            // Then each OBJECT column reads its own text, and the other columns keep their own types
            Assert.Equal(
                new[] { typeof(string), typeof(string), typeof(long), typeof(string), typeof(string) },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetFieldType).ToArray());
            Assert.Equal(
                new[] { "OBJECT", "OBJECT", "FIXED", "TEXT", "OBJECT" },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetDataTypeName).ToArray());

            var values = new object[5];
            Assert.Equal(5, reader.GetValues(values));
            Assert.Equal(new object[] { PlainText, DBNull.Value, 42L, "abc", EmptyText }, values);
            Assert.Equal(PlainText, reader.GetString(0));
            Assert.Null(reader.GetString(1));
            Assert.Equal(42L, reader.GetInt64(2));
            Assert.Equal(EmptyText, reader.GetString(4));
            GetterMatrix.AssertChars(reader, 4, EmptyText);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task TableColumnReadsAsTheLiteralDoesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = $"UD_OBJECT_MATRIX_{Guid.NewGuid():N}";
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            // Given a temporary table with OBJECT values, an empty OBJECT, an OBJECT with a JSON null and a NULL
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, O OBJECT)";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} (I, O) "
                + $"SELECT 1, {PlainSql} UNION ALL SELECT 2, OBJECT_CONSTRUCT() "
                + "UNION ALL SELECT 3, OBJECT_CONSTRUCT_KEEP_NULL('a', NULL, 'b', 1) UNION ALL SELECT 4, NULL";
            Assert.Equal(4, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            // When each row is read with the async and sync getters and loaded into a DataTable
            command.CommandText = $"SELECT I, O FROM {tableName} ORDER BY I";
            using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
            {
                // Then each row reads as the literal does, and the DataTable column is typed string
                Assert.Equal(typeof(string), reader.GetFieldType(1));
                Assert.Equal("OBJECT", reader.GetDataTypeName(1));
                foreach (var expected in new[] { PlainText, EmptyText, KeptNullText })
                {
                    Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                    Assert.False(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                    Assert.Equal(expected, await reader.GetFieldValueAsync<string>(1, ct).ConfigureAwait(false));
                    Assert.Equal(expected, reader.GetString(1));
                    GetterMatrix.AssertChars(reader, 1, expected);
                }

                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                Assert.True(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                Assert.Same(DBNull.Value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));
                Assert.Null(reader.GetString(1));
                Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
            }

            using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
            {
                var table = new DataTable();
                table.Load(reader);
                Assert.Equal(typeof(string), Assert.IsType<DataColumn>(table.Columns["O"]).DataType);
                Assert.Equal(
                    new object[] { PlainText, EmptyText, KeptNullText, DBNull.Value },
                    table.Rows.Cast<DataRow>().Select(static row => row["O"]).ToArray());
            }
        }
        finally
        {
            command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task EveryRowOfAMultiChunkResultReadsItsTextAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);

        // Given 200,000 rows whose OBJECT holds the row id
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT id, OBJECT_CONSTRUCT('id', id) AS O "
            + $"FROM (SELECT seq8() AS id FROM TABLE(GENERATOR(ROWCOUNT => {LargeRowCount}))) ORDER BY id";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When every row is read
        var rows = 0L;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            // Then every chunk reads the exact text of its row
            Assert.Equal(rows, reader.GetInt64(0));
            var expected = "{\n  \"id\": " + rows.ToString(CultureInfo.InvariantCulture) + "\n}";
            Assert.Equal(expected, reader.GetString(1));
            Assert.Equal(expected, (string)reader.GetValue(1));
            rows++;
        }

        Assert.Equal(LargeRowCount, rows);
    }

    [SnowflakeFact]
    public async Task GermanCultureLeavesTheTextAndTheFailuresUnchangedAsync()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            // Given an OBJECT holding a fractional number and a German current culture
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");

            // When the string, numeric and date getters read it
            await OnRowAsync("OBJECT_CONSTRUCT('a', 1.5)", reader =>
            {
                // Then the text is unchanged and GetDecimal, GetDouble and GetDateTime still fail
                Assert.Equal("{\n  \"a\": 1.5\n}", reader.GetString(0));
                Assert.Equal("{\n  \"a\": 1.5\n}", Assert.IsType<string>(reader.GetValue(0)));
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
                GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    private Task OnRowAsync(string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowAsync(_fixture, _output, selectList, assert, cancellationToken);

    private async Task<ISnowflakeDbConnection> OpenAsync(CancellationToken cancellationToken)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static void AssertCharWindows(DbDataReader reader, int ordinal, string text)
    {
        foreach (var offset in WindowOffsets(text.Length))
        {
            foreach (var length in new[] { 0, 1, 3, text.Length - offset, text.Length + 1 })
            {
                var count = Math.Max(0, Math.Min(length, text.Length - offset));
                var buffer = Enumerable.Repeat('#', length + 1).ToArray();
                Assert.Equal(count, reader.GetChars(ordinal, offset, buffer, 1, length));
                var expected = Enumerable.Repeat('#', length + 1).ToArray();
                text.CopyTo(offset, expected, 1, count);
                Assert.Equal(expected, buffer);
            }
        }
    }

    private static void AssertByteWindows(DbDataReader reader, int ordinal, byte[] bytes)
    {
        foreach (var offset in WindowOffsets(bytes.Length))
        {
            foreach (var length in new[] { 0, 1, 3, bytes.Length - offset, bytes.Length + 1 })
            {
                var count = Math.Max(0, Math.Min(length, bytes.Length - offset));
                var buffer = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Assert.Equal(count, reader.GetBytes(ordinal, offset, buffer, 1, length));
                var expected = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Array.Copy(bytes, offset, expected, 1, count);
                Assert.Equal(expected, buffer);
            }
        }
    }

    private static IEnumerable<int> WindowOffsets(int length) =>
        new[] { 0, 1, length / 2, length - 1, length }.Where(offset => offset >= 0 && offset <= length).Distinct();
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class ObjectGetterMatrixTest : ObjectGetterMatrixTestBase
{
    public ObjectGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class ObjectGetterMatrixOldConversionsTest : ObjectGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public ObjectGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
