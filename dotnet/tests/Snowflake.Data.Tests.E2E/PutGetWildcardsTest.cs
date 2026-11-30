using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetWildcardsTest : IClassFixture<ITFixture>, IDisposable
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private readonly string _workDir;

    public PutGetWildcardsTest(ITFixture fixture, ITestOutputHelper output)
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

    // Scenario: should upload files that match wildcard question mark pattern
    [SnowflakeFact]
    public async Task ShouldUploadFilesThatMatchWildcardQuestionMarkPatternAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Files matching wildcard pattern
        var matchingFiles = CreateFiles(Enumerable.Range(1, 5).Select(i => $"test_put_wildcard_question_mark_{i}.csv"));

        // And Files not matching wildcard pattern
        CreateFiles(new[] { "test_put_wildcard_question_mark_10.csv", "test_put_wildcard_question_mark_abc.csv" });

        // When Files are uploaded using command with question mark wildcard
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_WILDCARD_QUESTION_MARK", ct).ConfigureAwait(false);
        var putRows = await ExecuteRowsAsync(connection, PutSql("test_put_wildcard_question_mark_?.csv", stageName), ct).ConfigureAwait(false);

        // Then Files matching wildcard pattern are uploaded
        Assert.Equal(5, putRows.Count);
        Assert.All(putRows, row => Assert.Equal("UPLOADED", row["ResultStatus"]));
        var stagedFiles = await ListStageFileNamesAsync(connection, stageName, ct).ConfigureAwait(false);
        Assert.Subset(stagedFiles, new HashSet<string>(matchingFiles));

        // And Files not matching wildcard pattern are not uploaded
        Assert.Equal(new HashSet<string>(matchingFiles), stagedFiles);
    }

    // Scenario: should upload files that match wildcard star pattern
    [SnowflakeFact]
    public async Task ShouldUploadFilesThatMatchWildcardStarPatternAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Files matching wildcard pattern
        var matchingFiles = CreateFiles(Enumerable.Range(1, 5).Select(i => $"test_put_wildcard_star_{i}.csv"));

        // And Files not matching wildcard pattern
        CreateFiles(new[] { "test_put_wildcard_star.csv", "test_put_wildcard_star_test.txt" });

        // When Files are uploaded using command with star wildcard
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_WILDCARD_STAR", ct).ConfigureAwait(false);
        var putRows = await ExecuteRowsAsync(connection, PutSql("test_put_wildcard_star_*.csv", stageName), ct).ConfigureAwait(false);

        // Then Files matching wildcard pattern are uploaded
        Assert.Equal(5, putRows.Count);
        Assert.All(putRows, row => Assert.Equal("UPLOADED", row["ResultStatus"]));
        var stagedFiles = await ListStageFileNamesAsync(connection, stageName, ct).ConfigureAwait(false);
        Assert.Subset(stagedFiles, new HashSet<string>(matchingFiles));

        // And Files not matching wildcard pattern are not uploaded
        Assert.Equal(new HashSet<string>(matchingFiles), stagedFiles);
    }

    // Scenario: should download files that are matching wildcard pattern
    [SnowflakeFact]
    public async Task ShouldDownloadFilesThatAreMatchingWildcardPatternAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Files matching wildcard pattern are uploaded
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_GET_WILDCARD", ct).ConfigureAwait(false);
        var matchingFiles = CreateFiles(Enumerable.Range(1, 5).Select(i => $"test_get_{i}.csv"));
        await UploadEachAsync(connection, stageName, matchingFiles, ct).ConfigureAwait(false);

        // And Files not matching wildcard pattern are uploaded
        var nonMatchingFiles = CreateFiles(new[] { "test_get_10.csv", "test_get_abc.csv" });
        await UploadEachAsync(connection, stageName, nonMatchingFiles, ct).ConfigureAwait(false);

        // When Files are downloaded using command with wildcard
        var getRows = await ExecuteRowsAsync(
            connection,
            $@"GET @{stageName} '{FileUri(DownloadDir)}/' PATTERN='.*/test_get_.\.csv\.gz'",
            ct).ConfigureAwait(false);

        // Then Files matching wildcard pattern are downloaded
        Assert.Equal(5, getRows.Count);
        Assert.All(getRows, row => Assert.Equal("DOWNLOADED", row["ResultStatus"]));
        var downloadedFiles = new HashSet<string>(new DirectoryInfo(DownloadDir).GetFiles().Select(file => file.Name));
        var expectedFiles = new HashSet<string>(matchingFiles.Select(f => $"{f}.gz"));
        Assert.Subset(downloadedFiles, expectedFiles);

        // And Files not matching wildcard pattern are not downloaded
        Assert.Equal(expectedFiles, downloadedFiles);
    }

    private List<string> CreateFiles(IEnumerable<string> fileNames)
    {
        var names = fileNames.ToList();
        foreach (var name in names)
            File.WriteAllText(Path.Combine(UploadDir, name), "1,2,3\n");
        return names;
    }

    private string PutSql(string fileNamePattern, string stageName) =>
        $"PUT '{FileUri(Path.Combine(UploadDir, fileNamePattern))}' @{stageName} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";

    private async Task UploadEachAsync(ISnowflakeDbConnection connection, string stageName, IEnumerable<string> fileNames, CancellationToken cancellationToken)
    {
        foreach (var fileName in fileNames)
        {
            var sql = $"PUT '{FileUri(Path.Combine(UploadDir, fileName))}' @{stageName} AUTO_COMPRESS=TRUE OVERWRITE=TRUE";
            var rows = await ExecuteRowsAsync(connection, sql, cancellationToken).ConfigureAwait(false);
            Assert.Equal("UPLOADED", Assert.Single(rows)["ResultStatus"]);
        }
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static async Task<HashSet<string>> ListStageFileNamesAsync(ISnowflakeDbConnection connection, string stageName, CancellationToken cancellationToken)
    {
        var rows = await ExecuteRowsAsync(connection, $"LS @{stageName}", cancellationToken).ConfigureAwait(false);
        return new(rows.Select(row => ((string)row["name"]).Split('/').Last()));
    }

    private static async Task<List<Dictionary<string, object>>> ExecuteRowsAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        using var reader = command.ExecuteReader();
        var rows = new List<Dictionary<string, object>>();
        while (await reader.ReadAsync(cancellationToken).ConfigureAwait(false))
        {
            var row = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);
            for (var i = 0; i < reader.FieldCount; i++)
                row[reader.GetName(i)] = reader.GetValue(i);
            rows.Add(row);
        }
        return rows;
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";
}
