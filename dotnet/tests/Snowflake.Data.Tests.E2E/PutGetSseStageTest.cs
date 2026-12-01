using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetSseStageTest : IClassFixture<ITFixture>, IDisposable
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const int PutStatusColumn = 6;
    private const int GetStatusColumn = 6;

    private readonly string _workDir;

    public PutGetSseStageTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
        _workDir = Path.Combine(Path.GetTempPath(), $"ud_dotnet_put_get_{Guid.NewGuid():N}");
        Directory.CreateDirectory(UploadDir);
        Directory.CreateDirectory(DownloadDir);
    }

    private string UploadDir => Path.Combine(_workDir, "upload");

    private string DownloadDir => Path.Combine(_workDir, "download");

    public void Dispose()
    {
        if (Directory.Exists(_workDir))
            Directory.Delete(_workDir, recursive: true);
    }

    // Scenario: should put and get file on SSE stage
    [SnowflakeFact]
    public async Task ShouldPutAndGetFileOnSseStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Stage with server-side encryption (SNOWFLAKE_SSE)
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_SSE_PUT_GET", "ENCRYPTION = (TYPE = 'SNOWFLAKE_SSE')", ct).ConfigureAwait(false);
        var filePath = Path.Combine(UploadDir, "sse_test.txt");
        File.WriteAllText(filePath, "hello sse\n");

        // When File is uploaded using PUT command
        var putRows = await ExecuteRowsAsync(connection, $"PUT '{FileUri(filePath)}' @{stageName} AUTO_COMPRESS=FALSE OVERWRITE=TRUE", ct).ConfigureAwait(false);

        // Then File should be uploaded successfully
        Assert.Equal("UPLOADED", Assert.Single(putRows)[PutStatusColumn]);

        // When File is downloaded using GET command
        var getRows = await ExecuteRowsAsync(connection, $"GET @{stageName}/sse_test.txt '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then File should be downloaded
        Assert.Equal("DOWNLOADED", Assert.Single(getRows)[GetStatusColumn]);
        var downloadedPath = Path.Combine(DownloadDir, "sse_test.txt");
        Assert.True(File.Exists(downloadedPath), $"Expected {downloadedPath} to exist");

        // And Have correct content
        Assert.Equal("hello sse\n", File.ReadAllText(downloadedPath));
    }

    // Scenario: should put and get file on SSE stage with DIRECTORY enabled
    [SnowflakeFact]
    public async Task ShouldPutAndGetFileOnSseStageWithDirectoryEnabledAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Stage with server-side encryption and DIRECTORY enabled
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(
            connection,
            "TEST_SSE_DIR",
            "ENCRYPTION = (TYPE = 'SNOWFLAKE_SSE') DIRECTORY = (ENABLE = TRUE)",
            ct).ConfigureAwait(false);
        var filePath = Path.Combine(UploadDir, "test.txt");
        File.WriteAllText(filePath, "Initial contents\n");

        // When File is uploaded using PUT command
        var putRows = await ExecuteRowsAsync(connection, $"PUT '{FileUri(filePath)}' @{stageName} AUTO_COMPRESS=FALSE OVERWRITE=TRUE", ct).ConfigureAwait(false);

        // Then File should be uploaded successfully
        Assert.Equal("UPLOADED", Assert.Single(putRows)[PutStatusColumn]);

        // When File is downloaded using GET command
        var getRows = await ExecuteRowsAsync(connection, $"GET @{stageName}/test.txt '{FileUri(DownloadDir)}/'", ct).ConfigureAwait(false);

        // Then File should be downloaded
        Assert.Equal("DOWNLOADED", Assert.Single(getRows)[GetStatusColumn]);
        var downloadedPath = Path.Combine(DownloadDir, "test.txt");
        Assert.True(File.Exists(downloadedPath), $"Expected {downloadedPath} to exist");

        // And Have correct content
        Assert.Equal("Initial contents\n", File.ReadAllText(downloadedPath));
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, string options, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName} {options}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static async Task<List<object[]>> ExecuteRowsAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        using var reader = command.ExecuteReader();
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
}
