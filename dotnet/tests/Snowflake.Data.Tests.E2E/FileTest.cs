using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

public abstract class FileTestBase : IClassFixture<ITFixture>
{
    internal const string DocumentSql =
        "TO_FILE(PARSE_JSON('{\"RELATIVE_PATH\": \"some_new_file.jpeg\", \"STAGE\": \"@myStage\", \"STAGE_FILE_URL\": \"some_new_file.jpeg\", "
        + "\"SIZE\": 123, \"ETAG\": \"xxx\", \"CONTENT_TYPE\": \"image/jpeg\", \"LAST_MODIFIED\": \"2025-01-01\"}'))";

    internal const string DocumentText =
        "{\n  \"CONTENT_TYPE\": \"image/jpeg\",\n  \"ETAG\": \"xxx\",\n  \"LAST_MODIFIED\": \"2025-01-01\",\n"
        + "  \"RELATIVE_PATH\": \"some_new_file.jpeg\",\n  \"SIZE\": 123,\n  \"STAGE\": \"@myStage\",\n  \"STAGE_FILE_URL\": \"some_new_file.jpeg\"\n}";

    private const string OtherDocumentSql =
        "TO_FILE(PARSE_JSON('{\"RELATIVE_PATH\": \"quarterly_report.pdf\", \"STAGE\": \"@otherStage\", \"STAGE_FILE_URL\": \"reports/quarterly_report.pdf\", "
        + "\"SIZE\": 45678, \"ETAG\": \"yyy\", \"CONTENT_TYPE\": \"application/pdf\", \"LAST_MODIFIED\": \"2025-06-30\"}'))";

    private const string OtherDocumentText =
        "{\n  \"CONTENT_TYPE\": \"application/pdf\",\n  \"ETAG\": \"yyy\",\n  \"LAST_MODIFIED\": \"2025-06-30\",\n"
        + "  \"RELATIVE_PATH\": \"quarterly_report.pdf\",\n  \"SIZE\": 45678,\n  \"STAGE\": \"@otherStage\",\n  \"STAGE_FILE_URL\": \"reports/quarterly_report.pdf\"\n}";

    private const int LargeResultSetSize = 20_000;

    private readonly ITestOutputHelper _output;
    private readonly ITFixture _fixture;

    protected FileTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // Scenario: should cast FILE values to appropriate type
    [SnowflakeFact]
    public async Task ShouldCastFileValuesToAppropriateTypeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When A FILE column is populated via TO_FILE and queried
        var tableName = $"UD_FILE_CAST_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} AS SELECT {DocumentSql} AS FILE_COL", ct).ConfigureAwait(false);
            using var cmd = connection.CreateCommand();
            cmd.CommandText = $"SELECT * FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then the FILE column should be returned as appropriate type with the expected JSON document
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("OBJECT", reader.GetDataTypeName(0));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
            Assert.Equal(DocumentText, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(DocumentText, reader.GetString(0));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should select a FILE value built by TO_FILE without a table
    [SnowflakeFact]
    public async Task ShouldSelectAFileValueBuiltByToFileWithoutATableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TO_FILE(PARSE_JSON('{"RELATIVE_PATH": "some_new_file.jpeg", ...}'))" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {DocumentSql} AS FILE_COL";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the result should contain the expected FILE JSON document
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new string?[] { DocumentText }, ReadRow(reader));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should handle NULL FILE values from literals
    [SnowflakeFact]
    public async Task ShouldHandleNullFileValuesFromLiteralsAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TO_FILE(PARSE_JSON('...')), TO_FILE(NULL)" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {DocumentSql} AS FILE_COL, TO_FILE(NULL) AS NULL_COL";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the result should contain the expected FILE JSON document and NULL
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new string?[] { DocumentText, null }, ReadRow(reader));
        Assert.Equal("OBJECT", reader.GetDataTypeName(1));
        Assert.Same(DBNull.Value, reader.GetValue(1));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should select FILE values from table
    [SnowflakeFact]
    public async Task ShouldSelectFileValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And A temporary table with an ID and a FILE column is created
        var tableName = $"UD_FILE_TBL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (ID INT, FILE_COL FILE)", ct).ConfigureAwait(false);

            // And The table is populated with two different FILE values
            await ExecuteAsync(
                connection,
                $"INSERT INTO {tableName} SELECT 1, {DocumentSql} UNION ALL SELECT 2, {OtherDocumentSql}",
                ct).ConfigureAwait(false);

            // When Query "SELECT * FROM {table} ORDER BY ID" is executed
            using var cmd = connection.CreateCommand();
            cmd.CommandText = $"SELECT * FROM {tableName} ORDER BY ID";
            using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then the result should contain the inserted FILE JSON documents in order
            Assert.Equal(new string?[] { DocumentText, OtherDocumentText }, await ReadFileColumnAsync(reader, ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should handle NULL FILE values from table
    [SnowflakeFact]
    public async Task ShouldHandleNullFileValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And A temporary table with an ID and a FILE column is created
        var tableName = $"UD_FILE_NULL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (ID INT, FILE_COL FILE)", ct).ConfigureAwait(false);

            // And The table is populated with a FILE value, a NULL and another FILE value
            await ExecuteAsync(
                connection,
                $"INSERT INTO {tableName} SELECT 1, {DocumentSql} UNION ALL SELECT 2, TO_FILE(NULL) UNION ALL SELECT 3, {OtherDocumentSql}",
                ct).ConfigureAwait(false);

            // When Query "SELECT * FROM {table} ORDER BY ID" is executed
            using var cmd = connection.CreateCommand();
            cmd.CommandText = $"SELECT * FROM {tableName} ORDER BY ID";
            using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then the result should contain the inserted FILE JSON documents and NULL in order
            Assert.Equal(new string?[] { DocumentText, null, OtherDocumentText }, await ReadFileColumnAsync(reader, ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should download FILE data in multiple chunks
    [SnowflakeFact]
    public async Task ShouldDownloadFileDataInMultipleChunksAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query generating 20000 FILE values is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = GeneratedDocumentsSql(LargeResultSetSize);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All 20000 rows should be fetched with the expected FILE JSON documents
        var rows = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            Assert.Equal((long)rows, Convert.ToInt64(reader.GetValue(0)));
            Assert.Equal(GeneratedDocumentText(rows), Assert.IsType<string>(reader.GetValue(1)));
            rows++;
        }

        Assert.Equal(LargeResultSetSize, rows);
    }

    internal static string GeneratedDocumentsSql(int rowCount) =>
        "SELECT ID, TO_FILE(OBJECT_CONSTRUCT('RELATIVE_PATH', 'file_' || ID || '.jpeg', 'STAGE', '@myStage', "
        + "'STAGE_FILE_URL', 'file_' || ID || '.jpeg', 'SIZE', ID, 'ETAG', 'xxx', 'CONTENT_TYPE', 'image/jpeg', "
        + "'LAST_MODIFIED', '2025-01-01')) AS FILE_COL "
        + $"FROM (SELECT (ROW_NUMBER() OVER (ORDER BY SEQ8()) - 1) AS ID FROM TABLE(GENERATOR(ROWCOUNT => {rowCount}))) ORDER BY ID";

    internal static string GeneratedDocumentText(int id) =>
        "{\n  \"CONTENT_TYPE\": \"image/jpeg\",\n  \"ETAG\": \"xxx\",\n  \"LAST_MODIFIED\": \"2025-01-01\",\n"
        + $"  \"RELATIVE_PATH\": \"file_{id}.jpeg\",\n  \"SIZE\": {id},\n  \"STAGE\": \"@myStage\",\n  \"STAGE_FILE_URL\": \"file_{id}.jpeg\"\n}}";

    private static string?[] ReadRow(DbDataReader reader)
    {
        var row = new string?[reader.FieldCount];
        for (var i = 0; i < row.Length; i++)
        {
            Assert.Equal(typeof(string), reader.GetFieldType(i));
            row[i] = reader.IsDBNull(i) ? null : Assert.IsType<string>(reader.GetValue(i));
        }

        return row;
    }

    private static async Task<string?[]> ReadFileColumnAsync(DbDataReader reader, CancellationToken ct)
    {
        Assert.Equal("OBJECT", reader.GetDataTypeName(1));
        var values = new List<string?>();
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            Assert.Equal(values.Count + 1L, Convert.ToInt64(reader.GetValue(0)));
            values.Add(reader.IsDBNull(1) ? null : Assert.IsType<string>(reader.GetValue(1)));
        }

        return values.ToArray();
    }

    private static async Task ExecuteAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FileTest : FileTestBase
{
    public FileTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class FileOldConversionsTest : FileTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public FileOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
