using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetErrorsTest : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const int OldDriverIoOperationFailedErrorCode = 270058;
    private const int NewDriverInternalErrorCode = 270001;

    public PutGetErrorsTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: should return error when putting nonexistent local file
    [SnowflakeFact]
    public async Task ShouldReturnErrorWhenPuttingNonexistentLocalFileAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given A stage is created
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_PUT_ERR", ct).ConfigureAwait(false);

        // When PUT is executed with a path to a nonexistent local file
        var nonexistentPath = Path.Combine(Path.GetTempPath(), $"nonexistent_file_{Guid.NewGuid():N}.csv");
        using var put = connection.CreateCommand();
        put.CommandText = $"PUT '{FileUri(nonexistentPath)}' @{stageName}";

        // Then An error is raised indicating the local file does not exist
        var (errorCode, messageContains) = BehaviorDifference.OldDriverOnly("BD#put-get-missing-local-file-error-code")
            ? (OldDriverIoOperationFailedErrorCode, "Could not find file")
            : (NewDriverInternalErrorCode, "File does not exist");
        DbExceptionAssert.Throws(() => put.ExecuteReader(), errorCode: errorCode, messageContains: messageContains);
    }

    // Scenario: should return empty result set when getting nonexistent file from stage
    [SnowflakeFact]
    public async Task ShouldReturnEmptyResultSetWhenGettingNonexistentFileFromStageAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given An empty stage is created
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, "TEST_STAGE_GET_ERR", ct).ConfigureAwait(false);
        using var downloadDirectory = new TemporaryDirectory();

        // When GET is executed for a file that does not exist in stage
        using var get = CreateGetCommand(connection, stageName, downloadDirectory.Path);
        using var reader = get.ExecuteReader();

        // Then An empty result set is returned
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected an empty GET result set when the staged file is missing");
    }

    private static DbCommand CreateGetCommand(ISnowflakeDbConnection connection, string stageName, string downloadDirectory)
    {
        var command = connection.CreateCommand();
        command.CommandText = $"GET @{stageName}/nonexistent_file_{Guid.NewGuid():N}.csv '{FileUri(downloadDirectory)}/'";
        return command;
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, string prefix, CancellationToken cancellationToken)
    {
        var stageName = $"{prefix}_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";
}
