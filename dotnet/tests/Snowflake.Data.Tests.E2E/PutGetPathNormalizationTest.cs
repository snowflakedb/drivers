using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetPathNormalizationTest : IClassFixture<ITFixture>, IDisposable
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const int PutTargetColumn = 1;
    private const int PutStatusColumn = 6;

    private readonly List<string> _directoriesToDelete = new();

    public PutGetPathNormalizationTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    public void Dispose()
    {
        foreach (var directory in _directoriesToDelete.Where(Directory.Exists))
            Directory.Delete(directory, recursive: true);
    }

    // Scenario: should upload file when source path contains dotdot segments
    [SnowflakeFact]
    public async Task ShouldUploadFileWhenSourcePathContainsDotdotSegmentsAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given A source file exists in a temporary directory
        var workDir = CreateWorkDirectory(Path.GetTempPath(), "ud_dotnet_put_dotdot_");
        var subDir = Directory.CreateDirectory(Path.Combine(workDir, "sub")).FullName;
        await FileShims.WriteAllTextAsync(Path.Combine(workDir, "dotdot_data.csv"), "a,b,c\n").ConfigureAwait(false);
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_DOTDOT", ct).ConfigureAwait(false);

        // When PUT command is executed with a source path containing dotdot segments
        var dotdotPath = $"{subDir}/../dotdot_data.csv";
        var row = await PutAsync(connection, stageName, dotdotPath, ct).ConfigureAwait(false);

        // Then File is uploaded successfully with correct target name
        Assert.Equal("UPLOADED", row[PutStatusColumn]);
        Assert.Equal("dotdot_data.csv", row[PutTargetColumn]);
    }

    // Scenario: should upload file when source path is relative to working directory
    [SnowflakeFact]
    public async Task ShouldUploadFileWhenSourcePathIsRelativeToWorkingDirectoryAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given A source file exists in a temporary directory
        var currentDirectory = Directory.GetCurrentDirectory();
        var workDir = CreateWorkDirectory(currentDirectory, "ud_dotnet_put_relative_");
        var sourceFile = Path.Combine(workDir, "relative_data.csv");
        await FileShims.WriteAllTextAsync(sourceFile, "a,b,c\n").ConfigureAwait(false);
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_RELATIVE", ct).ConfigureAwait(false);

        // When PUT command is executed with a path relative to the process working directory
        var relativePath = $"{Path.GetFileName(workDir)}/relative_data.csv";
        var row = await PutAsync(connection, stageName, relativePath, ct).ConfigureAwait(false);

        // Then File is uploaded successfully with correct target name
        Assert.Equal("UPLOADED", row[PutStatusColumn]);
        Assert.Equal("relative_data.csv", row[PutTargetColumn]);
    }

    // Scenario: should upload file at symlinked source path
    [SnowflakeFact(SkipCondition.SkipOnWindows, "Symlinks require elevated privileges on Windows.")]
    public async Task ShouldUploadFileAtSymlinkedSourcePathAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given A source file and a symlink pointing to it exist in a temporary directory
        var workDir = CreateWorkDirectory(Path.GetTempPath(), "ud_dotnet_put_symlink_");
        var realFile = Path.Combine(workDir, "real.csv");
        await FileShims.WriteAllTextAsync(realFile, "a,b,c\n").ConfigureAwait(false);
        var linkPath = Path.Combine(workDir, "link.csv");
        FileShims.CreateSymbolicLink(linkPath, realFile);
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_SYMLINK", ct).ConfigureAwait(false);

        // When PUT command is executed with the symlink as source path
        var row = await PutAsync(connection, stageName, linkPath, ct).ConfigureAwait(false);

        // Then File is uploaded successfully
        Assert.Equal("UPLOADED", row[PutStatusColumn]);
        if (BehaviorDifference.NewDriverOnly("BD#put-canonicalizes-relative-paths"))
            Assert.Equal("real.csv", row[PutTargetColumn]);
        if (BehaviorDifference.OldDriverOnly("BD#put-canonicalizes-relative-paths"))
            Assert.Equal("link.csv", row[PutTargetColumn]);
    }

    // Scenario: should upload file when source path starts with tilde
    [SnowflakeFact]
    public async Task ShouldUploadFileWhenSourcePathStartsWithTildeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given A source file exists in a subdirectory under the home directory
        var homeDirectory = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var workDir = CreateWorkDirectory(homeDirectory, "ud_dotnet_put_tilde_");
        await FileShims.WriteAllTextAsync(Path.Combine(workDir, "tilde_data.csv"), "a,b,c\n").ConfigureAwait(false);
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_PUT_TILDE", ct).ConfigureAwait(false);

        // When PUT command is executed with a leading ~ in the source path
        var tildePath = $"~/{Path.GetFileName(workDir)}/tilde_data.csv";
        var row = await PutAsync(connection, stageName, tildePath, ct).ConfigureAwait(false);

        // Then File is uploaded successfully
        Assert.Equal("UPLOADED", row[PutStatusColumn]);
    }

    private string CreateWorkDirectory(string parent, string prefix)
    {
        var directory = Path.Combine(parent, $"{prefix}{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        _directoriesToDelete.Add(directory);
        return directory;
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static async Task<object[]> PutAsync(ISnowflakeDbConnection connection, string stageName, string sourcePath, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = $"PUT 'file://{sourcePath.Replace('\\', '/')}' @{stageName} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
        using var reader = command.ExecuteReader();
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        var row = new object[reader.FieldCount];
        reader.GetValues(row);
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        return row;
    }
}
