extern alias OldDriver;
using System.Data.Common;
using System.Text;
using System.Text.Json.Nodes;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class FileGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;
    private const string DocumentSql = FileTestBase.DocumentSql;
    private const string DocumentText = FileTestBase.DocumentText;
    private const string UnicodeDocumentSql =
        "TO_FILE(PARSE_JSON('{\"RELATIVE_PATH\": \"zażółć😀.txt\", \"STAGE\": \"@myStage\", \"STAGE_FILE_URL\": \"zażółć😀.txt\", "
        + "\"SIZE\": 7, \"ETAG\": \"xxx\", \"CONTENT_TYPE\": \"text/plain\", \"LAST_MODIFIED\": \"2025-01-01\"}'))";
    private const string UnicodeDocumentText =
        "{\n  \"CONTENT_TYPE\": \"text/plain\",\n  \"ETAG\": \"xxx\",\n  \"LAST_MODIFIED\": \"2025-01-01\",\n"
        + "  \"RELATIVE_PATH\": \"zażółć😀.txt\",\n  \"SIZE\": 7,\n  \"STAGE\": \"@myStage\",\n  \"STAGE_FILE_URL\": \"zażółć😀.txt\"\n}";
    private const string StagedFileName = "x.txt";
    private const string StagedFileContent = "hello file\n";
    private const int MultiChunkRows = 20_000;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected FileGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    [SnowflakeFact]
    public async Task MetadataIsObjectAsync()
    {
        // Given a FILE column named F
        // When its metadata is read
        await OnRowAsync(DocumentSql + " AS F", reader =>
        {
            // Then the field type is string, the Snowflake type name is OBJECT, and the schema table describes an OBJECT column
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("F", reader.GetName(0));
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("F", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(16_777_216, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            Assert.Equal(nameof(SFDataType.OBJECT), ((SFDataType)Assert.IsType<int>(column[SchemaTableColumn.ProviderType])).ToString());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(DocumentSql, DocumentText)]
    [InlineData(UnicodeDocumentSql, UnicodeDocumentText)]
    public async Task TextGettersReturnTheServerJsonTextAsync(string sql, string expected)
    {
        // Given a FILE value
        // When GetValue, GetString, GetTextReader and GetFieldValue read it
        await OnRowAsync(sql, reader =>
        {
            // Then each returns the server's JSON document text: pretty-printed with the keys sorted
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, reader.GetString(0));
            using (var textReader = reader.GetTextReader(0))
                Assert.Equal(expected, textReader.ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetFieldValueOfAnotherTypeFailsAsync()
    {
        // Given a FILE value
        // When GetFieldValue reads it as a type other than object or string
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then the cast of GetValue fails
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<short>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<decimal>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<float>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTimeOffset>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<TimeSpan>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task TableColumnIsTheJsonTextOrDbNullAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var tableName = $"UD_FILE_MATRIX_{Guid.NewGuid():N}";
        try
        {
            // Given a table with a FILE column holding a document and a NULL
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (ID INT, F FILE)", ct).ConfigureAwait(false);
            await ExecuteAsync(connection, $"INSERT INTO {tableName} SELECT 1, {DocumentSql} UNION ALL SELECT 2, TO_FILE(NULL)", ct).ConfigureAwait(false);

            // When the rows are read
            using var command = connection.CreateCommand();
            command.CommandText = $"SELECT F FROM {tableName} ORDER BY ID";
            using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then the document is the server's JSON text and the NULL is DBNull
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal(DocumentText, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(DocumentText, reader.GetString(0));
            GetterMatrix.AssertChars(reader, 0, DocumentText);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(DocumentText));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task StagedFileIsTheServerJsonDocumentAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given a file PUT on an SSE stage with a directory table
        var stageName = await CreateStageWithFileAsync(connection, ct).ConfigureAwait(false);
        try
        {
            // When TO_FILE('@stage', 'x.txt') is read
            using var command = connection.CreateCommand();
            command.CommandText = $"SELECT TO_FILE('@{stageName}', '{StagedFileName}')";
            using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));

            // Then the value is the server's JSON document of that staged file, and every text getter returns the same text
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            var text = Assert.IsType<string>(reader.GetValue(0));
            var document = Assert.IsType<JsonObject>(JsonNode.Parse(text));
            Assert.Equal(StagedFileName, (string?)document["RELATIVE_PATH"]);
            Assert.Equal(StagedFileContent.Length, (int?)document["SIZE"]);
            Assert.Equal("text/plain", (string?)document["CONTENT_TYPE"]);
            Assert.EndsWith("." + stageName, (string?)document["STAGE"]);
            Assert.False(string.IsNullOrEmpty((string?)document["ETAG"]));
            Assert.False(string.IsNullOrEmpty((string?)document["LAST_MODIFIED"]));
            Assert.StartsWith("{\n  \"CONTENT_TYPE\": \"text/plain\",\n", text);

            Assert.Equal(text, reader.GetString(0));
            using (var textReader = reader.GetTextReader(0))
                Assert.Equal(text, textReader.ReadToEnd());
            GetterMatrix.AssertChars(reader, 0, text);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(text));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP STAGE IF EXISTS {stageName}", ct).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task MissingStagedFileIsAServerErrorAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given an SSE stage with a directory table that does not hold the file
        var stageName = await CreateStageWithFileAsync(connection, ct).ConfigureAwait(false);
        try
        {
            // When TO_FILE('@stage', 'missing.txt') is executed
            using var command = connection.CreateCommand();
            command.CommandText = $"SELECT TO_FILE('@{stageName}', 'missing.txt')";
            var error = await Assert.ThrowsAnyAsync<DbException>(async () =>
            {
                using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
                await reader.ReadAsync(ct).ConfigureAwait(false);
            }).ConfigureAwait(false);

            // Then the server rejects the query
            AssertServerError(error, 100112, "22000");
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP STAGE IF EXISTS {stageName}", ct).ConfigureAwait(false);
        }
    }

    [SnowflakeTheory]
    [InlineData(DocumentSql, DocumentText)]
    [InlineData(UnicodeDocumentSql, UnicodeDocumentText)]
    public async Task GetCharsAreTheTextAsync(string sql, string text)
    {
        // Given a FILE value
        // When GetChars reads it
        await OnRowAsync(sql, reader =>
        {
            // Then the characters are the GetString text, for every window
            GetterMatrix.AssertChars(reader, 0, text);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(DocumentSql, DocumentText)]
    [InlineData(UnicodeDocumentSql, UnicodeDocumentText)]
    public async Task GetBytesAreUtf8ExceptOnTheOldArrowConversionAsync(string sql, string text)
    {
        // Given a FILE value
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
    public async Task GetCharIsTheOpeningBraceOnlyInOldModeAsync()
    {
        // Given a FILE value, whose text is longer than one character
        // When GetChar reads it
        await OnRowAsync(DocumentSql + ", " + UnicodeDocumentSql, reader =>
        {
            // Then default mode throws error 270003, and the previous driver returns the opening brace
            if (BehaviorDifference.NewDriverOnly("BD#text-get-char-one-unit") && !OldConversionsFlag.IsEnabled)
            {
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(0)).ErrorCode);
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(1)).ErrorCode);
            }
            else
            {
                Assert.Equal('{', reader.GetChar(0));
                Assert.Equal('{', reader.GetChar(1));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetBooleanFailsExceptOnTheOldJsonConversionAsync()
    {
        // Given a FILE value
        // When GetBoolean reads it
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then default mode throws error 270003, the previous driver's JSON conversion returns false, and its Arrow conversion throws
            var newDriver = BehaviorDifference.NewDriverOnly("BD#text-get-boolean-tokens");
            if (ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled))
                Assert.False(reader.GetBoolean(0));
            else if (!newDriver)
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
            else
                Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(0)).ErrorCode);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NumericGettersFailAsync()
    {
        // Given a FILE value
        // When the integer and fractional getters read it
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then each read fails
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetGuidFailsAsync()
    {
        // Given a FILE value
        // When GetGuid reads it
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetDateTimeFailsAsync()
    {
        // Given a FILE value
        // When GetDateTime reads it
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then the read fails
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task GetTimeSpanFailsAsync()
    {
        // Given a FILE value
        // When GetTimeSpan reads it
        await OnRowAsync(DocumentSql, reader =>
        {
            // Then both drivers throw error 270003
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(DocumentSql)]
    [InlineData("TO_FILE(NULL)")]
    public async Task StructuredGettersFailAsync(string sql)
    {
        // Given a FILE value or a NULL FILE value
        // When GetArray, GetMap and GetObject read it
        await OnRowAsync(sql, reader =>
        {
            // Then both drivers throw error 270062, because the column has no structured field metadata
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadStructured(reader, old => old.GetArray<int>(0), current => current.GetArray<int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadStructured(reader, old => old.GetMap<string, int>(0), current => current.GetMap<string, int>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadStructured(reader, old => old.GetObject<StructuredRow>(0), current => current.GetObject<StructuredRow>(0)), StructuredType);
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadStructured(reader, old => old.GetObject<object>(0), current => current.GetObject<object>(0)), StructuredType);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        // Given a NULL FILE value
        // When the row is read
        await OnRowAsync("TO_FILE(NULL)", reader =>
        {
            // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed getter fails
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            using (var textReader = reader.GetTextReader(0))
                Assert.Equal(string.Empty, textReader.ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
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
    public async Task EveryRowOfAMultiChunkResultIsItsJsonTextAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given 20000 FILE values, which the server sends in several chunks
        using var command = connection.CreateCommand();
        command.CommandText = FileTestBase.GeneratedDocumentsSql(MultiChunkRows);
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When every row is read
        var rows = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            // Then every value is its exact JSON text, and GetChars and GetBytes return its length
            var expected = FileTestBase.GeneratedDocumentText(rows);
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(1)));
            Assert.Equal(expected, reader.GetString(1));
            Assert.Equal(expected.Length, reader.GetChars(1, 0, null, 0, 0));
            Assert.Equal(expected.Length, reader.GetBytes(1, 0, null, 0, 0));
            rows++;
        }

        Assert.Equal(MultiChunkRows, rows);
    }

    private static void AssertServerError(Exception error, int errorCode, string sqlState)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var old = Assert.IsType<OldSnowflakeDbException>(error);
            Assert.Equal(errorCode, old.ErrorCode);
            Assert.Equal(sqlState, old.SqlState);
        }
        else
        {
            var current = Assert.IsAssignableFrom<SnowflakeDbException>(error);
            Assert.Equal(errorCode, current.ErrorCode);
            Assert.Equal(sqlState, current.SqlState);
        }
    }

    private static async Task<string> CreateStageWithFileAsync(ISnowflakeDbConnection connection, CancellationToken ct)
    {
        var stageName = $"UD_FILE_STAGE_{Guid.NewGuid():N}".ToUpperInvariant();
        await ExecuteAsync(
            connection,
            $"CREATE TEMPORARY STAGE {stageName} ENCRYPTION = (TYPE = 'SNOWFLAKE_SSE') DIRECTORY = (ENABLE = TRUE)",
            ct).ConfigureAwait(false);

        var directory = Path.Combine(Path.GetTempPath(), $"ud_dotnet_file_{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        try
        {
            var path = Path.Combine(directory, StagedFileName);
            File.WriteAllText(path, StagedFileContent);
            using var put = connection.CreateCommand();
            put.CommandText = $"PUT 'file://{path.Replace('\\', '/')}' @{stageName} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
            using var putReader = put.ExecuteReader();
            Assert.True(putReader.Read());
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }

        await ExecuteAsync(connection, $"ALTER STAGE {stageName} REFRESH", ct).ConfigureAwait(false);
        return stageName;
    }

    private static async Task ExecuteAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private Task OnRowAsync(string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowAsync(_fixture, _output, selectList, assert, cancellationToken);

    private sealed class StructuredRow
    {
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FileGetterMatrixTest : FileGetterMatrixTestBase
{
    public FileGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FileGetterMatrixOldConversionsTest : FileGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public FileGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
