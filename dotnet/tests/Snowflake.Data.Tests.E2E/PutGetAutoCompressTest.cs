using System.IO.Compression;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetAutoCompressTest : IClassFixture<ITFixture>, IDisposable
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const string TestFileName = "test_data.csv";
    private const string CompressedFileName = "test_data.csv.gz";
    private const string TestFileContent = "1,2,3\n";

    private readonly string _workDir;

    public PutGetAutoCompressTest(ITFixture fixture, ITestOutputHelper output)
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

    // Scenario: should compress the file before uploading to stage when AUTO_COMPRESS set to true
    [SnowflakeFact]
    public async Task ShouldCompressTheFileBeforeUploadingToStageWhenAutoCompressSetToTrueAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When File is uploaded to stage with AUTO_COMPRESS set to true
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_GET_AUTO_COMPRESS_TRUE", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, stageName, autoCompress: true, ct).ConfigureAwait(false);

        // Then Only compressed file should be downloaded
        await DownloadFileAsync(connection, stageName, ct).ConfigureAwait(false);
        var downloadedPath = Path.Combine(DownloadDir, CompressedFileName);
        Assert.Equal(new[] { downloadedPath }, Directory.GetFiles(DownloadDir, "*", SearchOption.AllDirectories));

        // And Have correct content
        Assert.Equal(TestFileContent, ReadGzipText(downloadedPath));
    }

    // Scenario: should not compress the file before uploading to stage when AUTO_COMPRESS set to false
    [SnowflakeFact]
    public async Task ShouldNotCompressTheFileBeforeUploadingToStageWhenAutoCompressSetToFalseAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When File is uploaded to stage with AUTO_COMPRESS set to false
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_GET_AUTO_COMPRESS_FALSE", ct).ConfigureAwait(false);
        await UploadFileAsync(connection, stageName, autoCompress: false, ct).ConfigureAwait(false);

        // Then Only uncompressed file should be downloaded
        await DownloadFileAsync(connection, stageName, ct).ConfigureAwait(false);
        var downloadedPath = Path.Combine(DownloadDir, TestFileName);
        Assert.Equal(new[] { downloadedPath }, Directory.GetFiles(DownloadDir, "*", SearchOption.AllDirectories));

        // And Have correct content
        Assert.Equal(TestFileContent, File.ReadAllText(downloadedPath));
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private async Task UploadFileAsync(ISnowflakeDbConnection connection, string stageName, bool autoCompress, CancellationToken cancellationToken)
    {
        var sql = $"PUT '{FileUri(UploadFilePath)}' @{stageName} AUTO_COMPRESS={(autoCompress ? "TRUE" : "FALSE")} OVERWRITE=TRUE";
        Assert.Equal("UPLOADED", await ExecuteSingleRowStatusAsync(connection, sql, cancellationToken).ConfigureAwait(false));
    }

    private async Task DownloadFileAsync(ISnowflakeDbConnection connection, string stageName, CancellationToken cancellationToken)
    {
        var sql = $"GET @{stageName}/{TestFileName} '{FileUri(DownloadDir)}/'";
        Assert.Equal("DOWNLOADED", await ExecuteSingleRowStatusAsync(connection, sql, cancellationToken).ConfigureAwait(false));
    }

    private static async Task<string> ExecuteSingleRowStatusAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        using var reader = command.ExecuteReader();
        var statusOrdinal = reader.GetOrdinal("ResultStatus");
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        var status = reader.GetString(statusOrdinal);
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        return status;
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";

    private static string ReadGzipText(string path)
    {
        using var file = File.OpenRead(path);
        using var gzip = new GZipStream(file, CompressionMode.Decompress);
        using var text = new StreamReader(gzip);
        return text.ReadToEnd();
    }
}
