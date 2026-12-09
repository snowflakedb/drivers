using System.IO.Compression;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetBasicOperationsTest : IClassFixture<ITFixture>, IDisposable
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const string TestFileName = "test_data.csv";
    private const string TestFileContent = "1,2,3\n";
    private const string ResultStatusColumnName = "ResultStatus";

    private static readonly string[] PutGetColumnNames =
    {
        "SourceFileName", "DestinationFileName", "SourceFileSize", "DestinationFileSize",
        "SourceCompressionType", "DestinationCompressionType", "ResultStatus", "ErrorDetails",
    };

    private readonly string _workDir;

    public PutGetBasicOperationsTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
        _workDir = Path.Combine(Path.GetTempPath(), $"ud_dotnet_put_get_{Guid.NewGuid():N}");
        Directory.CreateDirectory(Path.Combine(_workDir, "upload"));
        Directory.CreateDirectory(Path.Combine(_workDir, "download"));
        File.WriteAllText(UploadFilePath, TestFileContent);
    }

    private string UploadFilePath => Path.Combine(_workDir, "upload", TestFileName);

    private string DownloadDir => Path.Combine(_workDir, "download");

    public void Dispose()
    {
        if (Directory.Exists(_workDir))
            Directory.Delete(_workDir, recursive: true);
    }

    // Scenario: should select data from file uploaded to stage
    [SnowflakeFact]
    public async Task ShouldSelectDataFromFileUploadedToStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_SELECT", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}", ct).ConfigureAwait(false);

        // When File data is queried using Select command
        var rows = await ExecuteRowsAsync(connection, $"SELECT $1, $2, $3 FROM @{stageName}", ct).ConfigureAwait(false);

        // Then File data should be correctly returned
        var row = Assert.Single(rows);
        Assert.Equal(new object[] { "1", "2", "3" }, row);
    }

    // Scenario: should list file uploaded to stage
    [SnowflakeFact]
    public async Task ShouldListFileUploadedToStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_LS", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}", ct).ConfigureAwait(false);

        // When Stage content is listed using LS command
        var rows = await ExecuteRowsAsync(connection, $"LS @{stageName}", ct).ConfigureAwait(false);

        // Then File should be listed with correct filename
        var row = Assert.Single(rows);
        Assert.Equal($"{stageName.ToLowerInvariant()}/{TestFileName}.gz", row[0]);
    }

    // Scenario: should get file uploaded to stage
    [SnowflakeFact]
    public async Task ShouldGetFileUploadedToStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_GET", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}", ct).ConfigureAwait(false);

        // When File is downloaded using GET command
        var status = await ExecuteSingleRowStatusAsync(connection, $"GET @{stageName}/{TestFileName} '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then File should be downloaded
        Assert.Equal("DOWNLOADED", status);
        var downloadedPath = Path.Combine(DownloadDir, $"{TestFileName}.gz");
        Assert.Equal(new[] { downloadedPath }, Directory.GetFiles(DownloadDir, "*", SearchOption.AllDirectories));

        // And Have correct content
        Assert.Equal(TestFileContent, ReadGzipText(downloadedPath));
    }

    // Scenario: should upload file to subdirectory in stage
    [SnowflakeFact]
    public async Task ShouldUploadFileToSubdirectoryInStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When File is uploaded to a subdirectory in stage
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_SUBDIR_UPLOAD", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}/nested/subdir", ct, autoCompress: false).ConfigureAwait(false);

        // Then File should be listed under the subdirectory
        var row = Assert.Single(await ExecuteRowsAsync(connection, $"LS @{stageName}", ct).ConfigureAwait(false));
        Assert.Equal($"{stageName.ToLowerInvariant()}/nested/subdir/{TestFileName}", row[0]);
    }

    // Scenario: should get file from subdirectory in stage
    [SnowflakeFact]
    public async Task ShouldGetFileFromSubdirectoryInStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to a subdirectory in stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_SUBDIR_GET", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}/nested/subdir", ct, autoCompress: false).ConfigureAwait(false);

        // When All files are downloaded from stage using GET command
        var status = await ExecuteSingleRowStatusAsync(connection, $"GET @{stageName}/ '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then File should be downloaded flat into the local directory
        Assert.Equal("DOWNLOADED", status);
        var downloadedPath = Path.Combine(DownloadDir, TestFileName);
        Assert.Equal(new[] { downloadedPath }, Directory.GetFiles(DownloadDir, "*", SearchOption.AllDirectories));

        // And Have correct content
        Assert.Equal(TestFileContent, File.ReadAllText(downloadedPath));
    }

    // Scenario: should return correct rowset for PUT
    [SnowflakeFact]
    public async Task ShouldReturnCorrectRowsetForPutAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When File is uploaded to stage
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_PUT_ROWSET", ct).ConfigureAwait(false);
        var result = await ExecutePutGetAsync(connection, PutSql($"@{stageName}"), ct).ConfigureAwait(false);

        // Then Rowset for PUT command should be correct
        var row = Assert.Single(result.Rows);
        Assert.Equal(TestFileName, row[0]);
        Assert.Equal($"{TestFileName}.gz", row[1]);
        Assert.Equal("6", row[2]);
        Assert.Equal("26", row[3]);
        Assert.Equal("none", row[4]);
        Assert.Equal("gzip", row[5]);
        Assert.Equal("UPLOADED", row[6]);
        Assert.Equal(DBNull.Value, row[7]);
    }

    // Scenario: should return correct rowset for GET
    [SnowflakeFact]
    public async Task ShouldReturnCorrectRowsetForGetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_GET_ROWSET", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}", ct).ConfigureAwait(false);

        // When File is downloaded using GET command
        var result = await ExecutePutGetAsync(connection, $"GET @{stageName}/{TestFileName} '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then Rowset for GET command should be correct
        var row = Assert.Single(result.Rows);
        Assert.Equal($"{TestFileName}.gz", row[0]);
        Assert.Equal($"{TestFileName}.gz", row[1]);
        Assert.Equal("32", row[2]);
        Assert.Equal("26", row[3]);
        Assert.Equal(DBNull.Value, row[4]);
        Assert.Equal(DBNull.Value, row[5]);
        Assert.Equal("DOWNLOADED", row[6]);
        Assert.Equal(DBNull.Value, row[7]);
    }

    // Scenario: should return correct column metadata for PUT
    [SnowflakeFact]
    public async Task ShouldReturnCorrectColumnMetadataForPutAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When File is uploaded to stage
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_PUT_COLUMN_METADATA", ct).ConfigureAwait(false);
        var result = await ExecutePutGetAsync(connection, PutSql($"@{stageName}"), ct).ConfigureAwait(false);

        // Then Column metadata for PUT command should be correct
        AssertAllTextColumns(result.Columns);
    }

    // Scenario: should return correct column metadata for GET
    [SnowflakeFact]
    public async Task ShouldReturnCorrectColumnMetadataForGetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given File is uploaded to stage
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_GET_COLUMN_METADATA", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, $"@{stageName}", ct).ConfigureAwait(false);

        // When File is downloaded using GET command
        var result = await ExecutePutGetAsync(connection, $"GET @{stageName}/{TestFileName} '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then Column metadata for GET command should be correct
        AssertAllTextColumns(result.Columns);
    }

    private static void AssertAllTextColumns(IReadOnlyList<ColumnInfo> columns)
    {
        Assert.Equal(PutGetColumnNames, columns.Select(c => c.Name).ToArray());
        Assert.All(columns, c =>
        {
            Assert.Equal("TEXT", c.DataTypeName);
            Assert.Equal(typeof(string), c.FieldType);
        });
    }

    private string PutSql(string stageLocation, bool autoCompress = true) =>
        $"PUT '{FileUri(UploadFilePath)}' {stageLocation} AUTO_COMPRESS={(autoCompress ? "TRUE" : "FALSE")} OVERWRITE=TRUE";

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private async Task UploadFileAsync(ISnowflakeDbConnection connection, string stageLocation, CancellationToken cancellationToken, bool autoCompress = true)
    {
        Assert.Equal("UPLOADED", await ExecuteSingleRowStatusAsync(connection, PutSql(stageLocation, autoCompress), cancellationToken).ConfigureAwait(false));
    }

    private static async Task<string> ExecuteSingleRowStatusAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        var result = await ExecutePutGetAsync(connection, sql, cancellationToken).ConfigureAwait(false);
        return (string)result.Value(Assert.Single(result.Rows), ResultStatusColumnName);
    }

    private static async Task<PutGetResult> ExecutePutGetAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        // The old driver rejects PUT and GET on the async execute methods (BD#async-execute-supports-put-get).
        using var reader = command.ExecuteReader();
        var columns = Enumerable.Range(0, reader.FieldCount)
            .Select(i => new ColumnInfo(reader.GetName(i), reader.GetDataTypeName(i), reader.GetFieldType(i)))
            .ToList();
        var rows = new List<object[]>();
        while (await reader.ReadAsync(cancellationToken).ConfigureAwait(false))
        {
            var row = new object[reader.FieldCount];
            reader.GetValues(row);
            rows.Add(row);
        }
        return new PutGetResult(columns, rows);
    }

    private static async Task<List<object[]>> ExecuteRowsAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        using var reader = await command.ExecuteReaderAsync(cancellationToken).ConfigureAwait(false);
        var rows = new List<object[]>();
        while (await reader.ReadAsync(cancellationToken).ConfigureAwait(false))
        {
            var row = new object[reader.FieldCount];
            reader.GetValues(row);
            rows.Add(row);
        }
        return rows;
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";

    private static string ReadGzipText(string path)
    {
        using var file = File.OpenRead(path);
        using var gzip = new GZipStream(file, CompressionMode.Decompress);
        using var text = new StreamReader(gzip);
        return text.ReadToEnd();
    }

    private sealed class ColumnInfo
    {
        public ColumnInfo(string name, string dataTypeName, Type fieldType)
        {
            Name = name;
            DataTypeName = dataTypeName;
            FieldType = fieldType;
        }

        public string Name { get; }
        public string DataTypeName { get; }
        public Type FieldType { get; }
    }

    private sealed class PutGetResult
    {
        public PutGetResult(IReadOnlyList<ColumnInfo> columns, IReadOnlyList<object[]> rows)
        {
            Columns = columns;
            Rows = rows;
        }

        public IReadOnlyList<ColumnInfo> Columns { get; }
        public IReadOnlyList<object[]> Rows { get; }

        public object Value(object[] row, string columnName)
        {
            var index = Columns.ToList().FindIndex(c => c.Name == columnName);
            Assert.True(index >= 0, $"Result set has no column named {columnName}");
            return row[index];
        }
    }
}
