extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public sealed class QueryStatusTest : LiveE2ETestBase
{
    private const int ObjectNotFoundErrorCode = 2003;

    public QueryStatusTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    // Scenario: should return success status for completed query
    [SnowflakeFact]
    public async Task ShouldReturnSuccessStatusForCompletedQueryAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT 1" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1";
        await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        var queryId = GetQueryId(cmd);

        // And Query status is retrieved by query ID
        using var statusCmd = connection.CreateCommand();
        var status = await GetQueryStatusAsync(statusCmd, queryId, ct).ConfigureAwait(false);

        // Then the query status should indicate success
        Assert.Equal(QueryStatus.Success, status);

        // And the query should not be indicated as still running
        Assert.False(connection.IsStillRunning(status));

        // And the query should not be indicated as an error
        Assert.False(connection.IsAnError(status));
    }

    // Scenario: should return error status for failed query
    [SnowflakeFact]
    public async Task ShouldReturnErrorStatusForFailedQueryAsync()
    {
        Skip.FutureMilestone("SnowflakeDbException construction, ErrorCode and QueryId are not implemented (SNOW-4382591)");

        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When An invalid query is executed and the query ID is captured
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT * FROM NON_EXISTENT_TABLE_{Guid.NewGuid():N}";
        var exception = AssertSnowflakeDbException(
            await Record.ExceptionAsync(() => cmd.ExecuteNonQueryAsync(ct)).ConfigureAwait(false));
        Assert.Equal(ObjectNotFoundErrorCode, exception.ErrorCode);
        var queryId = QueryIdOf(exception);
        Assert.NotNull(queryId);

        // And Query status is retrieved by query ID
        using var statusCmd = connection.CreateCommand();
        var status = await GetQueryStatusAsync(statusCmd, queryId, ct).ConfigureAwait(false);

        // Then the query status should indicate an error
        Assert.True(connection.IsAnError(status), $"Expected an error status, got {status}");

        // And the query should not be indicated as still running
        Assert.False(connection.IsStillRunning(status));
    }

    // Scenario: should indicate still running for in-progress query
    [SnowflakeFact]
    public async Task ShouldIndicateStillRunningForInProgressQueryAsync()
    {
        Skip.FutureMilestone("ExecuteInAsyncMode blocks until the query completes (SNOW-4382584)");

        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When A long-running query is submitted asynchronously
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT SYSTEM$WAIT(30)";
        var queryId = await ExecuteInAsyncModeAsync(cmd, ct).ConfigureAwait(false);

        try
        {
            // And Query status is retrieved immediately
            using var statusCmd = connection.CreateCommand();
            var status = await GetQueryStatusAsync(statusCmd, queryId, ct).ConfigureAwait(false);

            // Then the query status should indicate still running
            Assert.True(connection.IsStillRunning(status), $"Expected a still-running status, got {status}");

            // And the query should not be indicated as an error
            Assert.False(connection.IsAnError(status));
        }
        finally
        {
            using var cancelCmd = connection.CreateCommand();
            cancelCmd.CommandText = $"SELECT SYSTEM$CANCEL_QUERY('{queryId}')";
            await cancelCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    // Scenario: should return no data status for a non-existent query ID
    [SnowflakeFact]
    public async Task ShouldReturnNoDataStatusForANonExistentQueryIdAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query status is retrieved for a non-existent query ID
        using var statusCmd = connection.CreateCommand();
        var status = await GetQueryStatusAsync(statusCmd, "00000000-0000-0000-0000-000000000000", ct).ConfigureAwait(false);

        // Then the query status should indicate no data
        Assert.Equal(QueryStatus.NoData, status);
    }

    private static string GetQueryId(DbCommand cmd) => cmd switch
    {
        OldSnowflakeDbCommand old => old.GetQueryId(),
        NewSnowflakeDbCommand current => current.GetQueryId() ?? throw new InvalidOperationException("Command has no query ID"),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static Task<string> ExecuteInAsyncModeAsync(DbCommand cmd, CancellationToken cancellationToken) => cmd switch
    {
        OldSnowflakeDbCommand old => old.ExecuteAsyncInAsyncMode(cancellationToken),
        NewSnowflakeDbCommand current => current.ExecuteAsyncInAsyncMode(cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static Task<QueryStatus> GetQueryStatusAsync(DbCommand cmd, string queryId, CancellationToken cancellationToken) => cmd switch
    {
        OldSnowflakeDbCommand old => ToQueryStatusAsync(old.GetQueryStatusAsync(queryId, cancellationToken), cancellationToken),
        NewSnowflakeDbCommand current => current.GetQueryStatusAsync(queryId, cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static async Task<QueryStatus> ToQueryStatusAsync<TStatus>(Task<TStatus> statusTask, CancellationToken cancellationToken)
        where TStatus : struct, Enum
    {
        cancellationToken.ThrowIfCancellationRequested();
        var status = await statusTask.ConfigureAwait(false);
        return (QueryStatus)Convert.ToInt32(status, CultureInfo.InvariantCulture);
    }

    private static DbException AssertSnowflakeDbException(Exception? exception)
    {
        Assert.NotNull(exception);
        var expectedType = TestDriver.Current == TestDriver.Kind.Old
            ? typeof(OldSnowflakeDbException)
            : typeof(NewSnowflakeDbException);
        Assert.IsType(expectedType, exception);
        return (DbException)exception;
    }

    private static string? QueryIdOf(DbException exception) => exception switch
    {
        OldSnowflakeDbException old => old.QueryId,
        NewSnowflakeDbException current => current.QueryId,
        _ => throw new InvalidOperationException($"Unexpected exception type {exception.GetType()}"),
    };
}
