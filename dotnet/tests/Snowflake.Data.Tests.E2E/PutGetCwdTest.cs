using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

[CollectionDefinition(nameof(PutGetCwdTestCollection), DisableParallelization = true)]
public sealed class PutGetCwdTestCollection
{
}

// Neither .NET driver has a per-statement cwd option. The process working directory plays the role of cwd:
// a test sets it with Directory.SetCurrentDirectory and runs PUT/GET with a relative or absolute file:// URI.
// "Absolute cwd" scenarios make a temporary directory the process working directory and use a bare relative URI.
// "Relative cwd" scenarios set the process working directory to a temporary root and put the relative
// directory into the URI, so the joined path is process working directory + relative directory + file.
// "Different empty directory" scenarios make an unrelated empty directory the process working directory.
[Collection(nameof(PutGetCwdTestCollection))]
[Trait("Category", "E2E")]
public sealed class PutGetCwdTest : IClassFixture<ITFixture>, IDisposable
{
    private const string TestFileName = "data.csv";
    private const int PutTargetColumn = 1;
    private const int ResultStatusColumn = 6;
    private const int GetFileColumn = 0;

    private readonly ITestOutputHelper _output;
    private readonly ITFixture _fixture;

    private readonly string _originalWorkingDirectory;
    private readonly TemporaryDirectory _temporaryDirectory = new();

    public PutGetCwdTest(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
        _originalWorkingDirectory = Directory.GetCurrentDirectory();
    }

    private string RootDir => _temporaryDirectory.Path;

    public void Dispose()
    {
        Directory.SetCurrentDirectory(_originalWorkingDirectory);
        _temporaryDirectory.Dispose();
    }

    // Scenario: should ignore cwd when the PUT source path is absolute
    [SnowflakeFact]
    public async Task ShouldIgnoreCwdWhenThePutSourcePathIsAbsoluteAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // Given A source file exists at an absolute path
        var fileDir = CreateDirectory("source");
        File.WriteAllText(Path.Combine(fileDir, "abs.csv"), "a,b,c\n");
        // And cwd points at a different empty directory
        var otherDir = CreateDirectory("other");
        Directory.SetCurrentDirectory(otherDir);

        // When PUT is executed with that absolute file URI and cwd
        var row = await ExecutePutAsync(connection, stageName, FileUri(Path.Combine(fileDir, "abs.csv")), ct).ConfigureAwait(false);

        // Then The file is uploaded from the absolute path
        Assert.Equal("UPLOADED", row[ResultStatusColumn]);
        Assert.Equal("abs.csv", row[PutTargetColumn]);
    }

    // Scenario: should resolve a relative PUT source path against a relative cwd
    [SnowflakeFact]
    public async Task ShouldResolveARelativePutSourcePathAgainstARelativeCwdAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // Given A source file exists under a directory relative to the process working directory
        Directory.SetCurrentDirectory(RootDir);
        var workDir = CreateDirectory("work");
        File.WriteAllText(Path.Combine(workDir, TestFileName), "a,b,c\n");

        // When PUT is executed with a relative file URI and that relative cwd
        var row = await ExecutePutAsync(connection, stageName, $"file://./work/{TestFileName}", ct).ConfigureAwait(false);

        // Then The file is uploaded from the joined path
        Assert.Equal("UPLOADED", row[ResultStatusColumn]);
        Assert.Equal(TestFileName, row[PutTargetColumn]);
    }

    // Scenario: should resolve a relative PUT source path against an absolute cwd
    [SnowflakeFact]
    public async Task ShouldResolveARelativePutSourcePathAgainstAnAbsoluteCwdAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // Given A source file exists in a temporary directory
        var workDir = CreateDirectory("work");
        File.WriteAllText(Path.Combine(workDir, TestFileName), "a,b,c\n");

        // When PUT is executed with a relative file URI and that directory as cwd
        Directory.SetCurrentDirectory(workDir);
        var row = await ExecutePutAsync(connection, stageName, $"file://./{TestFileName}", ct).ConfigureAwait(false);

        // Then The file is uploaded from the joined path
        Assert.Equal("UPLOADED", row[ResultStatusColumn]);
        Assert.Equal(TestFileName, row[PutTargetColumn]);
    }

    // Scenario: should ignore cwd when the GET destination path is absolute
    [SnowflakeFact]
    public async Task ShouldIgnoreCwdWhenTheGetDestinationPathIsAbsoluteAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given A file exists on a stage
        var stageName = await UploadFileToStageAsync(connection, ct).ConfigureAwait(false);
        // And cwd points at a different empty directory
        var otherDir = CreateDirectory("other");
        Directory.SetCurrentDirectory(otherDir);

        // When GET is executed with an absolute destination URI and cwd
        var destDir = CreateDirectory("dest");
        var row = await ExecuteGetAsync(connection, stageName, $"{FileUri(destDir)}/", ct).ConfigureAwait(false);

        // Then The file is downloaded to the absolute path
        Assert.Equal("DOWNLOADED", row[ResultStatusColumn]);
        Assert.Equal(TestFileName, row[GetFileColumn]);
        Assert.True(File.Exists(Path.Combine(destDir, TestFileName)));
        Assert.False(File.Exists(Path.Combine(otherDir, TestFileName)));
    }

    // Scenario: should resolve a relative GET destination against a relative cwd
    [SnowflakeFact]
    public async Task ShouldResolveARelativeGetDestinationAgainstARelativeCwdAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given A file exists on a stage
        var stageName = await UploadFileToStageAsync(connection, ct).ConfigureAwait(false);
        // And a destination directory exists relative to the process working directory
        Directory.SetCurrentDirectory(RootDir);
        var destDir = CreateDirectory("dest");

        // When GET is executed with a relative destination URI and that relative cwd
        var row = await ExecuteGetAsync(connection, stageName, "file://./dest/", ct).ConfigureAwait(false);

        // Then The file is downloaded to the joined path
        Assert.Equal("DOWNLOADED", row[ResultStatusColumn]);
        Assert.Equal(TestFileName, row[GetFileColumn]);
        Assert.True(File.Exists(Path.Combine(destDir, TestFileName)));
    }

    // Scenario: should resolve a relative GET destination against an absolute cwd
    [SnowflakeFact]
    public async Task ShouldResolveARelativeGetDestinationAgainstAnAbsoluteCwdAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Given A file exists on a stage
        var stageName = await UploadFileToStageAsync(connection, ct).ConfigureAwait(false);
        // And a destination directory exists in a temporary directory
        var destDir = CreateDirectory("dest");

        // When GET is executed with a relative destination URI and that directory as cwd
        Directory.SetCurrentDirectory(destDir);
        var row = await ExecuteGetAsync(connection, stageName, "file://./", ct).ConfigureAwait(false);

        // Then The file is downloaded to the joined path
        Assert.Equal("DOWNLOADED", row[ResultStatusColumn]);
        Assert.Equal(TestFileName, row[GetFileColumn]);
        Assert.True(File.Exists(Path.Combine(destDir, TestFileName)));
    }

    private string CreateDirectory(string name)
    {
        var path = Path.Combine(RootDir, name);
        Directory.CreateDirectory(path);
        return path;
    }

    private async Task<string> UploadFileToStageAsync(ISnowflakeDbConnection connection, CancellationToken cancellationToken)
    {
        var stageName = await CreateTemporaryStageAsync(connection, cancellationToken).ConfigureAwait(false);
        var uploadDir = CreateDirectory("upload");
        File.WriteAllText(Path.Combine(uploadDir, TestFileName), "a,b,c\n");
        var row = await ExecutePutAsync(connection, stageName, FileUri(Path.Combine(uploadDir, TestFileName)), cancellationToken).ConfigureAwait(false);
        Assert.Equal("UPLOADED", row[ResultStatusColumn]);
        return stageName;
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, CancellationToken cancellationToken)
    {
        var stageName = $"TEST_PUT_GET_CWD_{Guid.NewGuid():N}";
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static Task<object[]> ExecutePutAsync(ISnowflakeDbConnection connection, string stageName, string fileUri, CancellationToken cancellationToken) =>
        ExecuteSingleRowAsync(connection, $"PUT '{fileUri}' @{stageName} AUTO_COMPRESS=FALSE", cancellationToken);

    private static Task<object[]> ExecuteGetAsync(ISnowflakeDbConnection connection, string stageName, string destinationUri, CancellationToken cancellationToken) =>
        ExecuteSingleRowAsync(connection, $"GET @{stageName}/{TestFileName} '{destinationUri}'", cancellationToken);

    private static async Task<object[]> ExecuteSingleRowAsync(ISnowflakeDbConnection connection, string sql, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        // The old driver throws NotImplementedException for PUT and GET through ExecuteReaderAsync.
        using var reader = command.ExecuteReader();
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected a result row");
        var row = new object[reader.FieldCount];
        reader.GetValues(row);
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected exactly one result row");
        return row;
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";
}
