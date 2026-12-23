using System.Data.Common;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.E2E;
using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class LogoutTest : E2ETestBase
{
    private const int ExecuteCommandOnClosedConnectionErrorCode = 270059;
    private const string SimpleQuery = "SHOW OBJECTS";
    private const string SimpleQueryRegex = @"(?s)(?i).*\bshow\s+objects\b.*";

    // The legacy driver returns a pooled session on Close without logging out.
    private const string PoolingDisabled = "poolingEnabled=false";

    public LogoutTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    // Scenario: should be idempotent when close called multiple times
    [SnowflakeFact]
    public async Task ShouldBeIdempotentWhenCloseCalledMultipleTimesAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "session/logout_success.json").ConfigureAwait(false);
        using var connection = Fixture.Factory.Create(
            Output, E2EWiremock.BuildHttpConnectionString(wiremock, PoolingDisabled));
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Connection is closed
        var firstClose = await Record.ExceptionAsync(() => connection.CloseAsync(ct)).ConfigureAwait(false);

        // And Connection is closed again
        var secondClose = await Record.ExceptionAsync(() => connection.CloseAsync(ct)).ConfigureAwait(false);

        // And Connection is closed a third time
        var thirdClose = await Record.ExceptionAsync(() => connection.CloseAsync(ct)).ConfigureAwait(false);

        // Then Only one logout request is sent
        Assert.Equal(1, await E2EWiremock.CountLogoutRequestsAsync(wiremock, ct).ConfigureAwait(false));

        // And No errors are thrown
        Assert.Null(firstClose);
        Assert.Null(secondClose);
        Assert.Null(thirdClose);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    // Scenario: should reject queries client-side after connection is closed
    [SnowflakeFact]
    public async Task ShouldRejectQueriesClientSideAfterConnectionIsClosedAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "query/show_objects_empty.json", "session/logout_success.json")
            .ConfigureAwait(false);
        using var connection = Fixture.Factory.Create(
            Output, E2EWiremock.BuildHttpConnectionString(wiremock, PoolingDisabled));
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Simple query SELECT 1 executes successfully
        using (var simpleCmd = connection.CreateCommand())
        {
            simpleCmd.CommandText = SimpleQuery;
            using var reader = await simpleCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }

        // When Connection is closed
        await connection.CloseAsync(ct).ConfigureAwait(false);

        // And Query is attempted on closed connection
        using var closedCmd = connection.CreateCommand();
        closedCmd.CommandText = SimpleQuery;
        var exception = await Assert.ThrowsAnyAsync<DbException>(() => closedCmd.ExecuteScalarAsync(ct)).ConfigureAwait(false);

        // Then the query fails with a connection-closed error
        DbExceptionAssert.HasErrorCode(exception, ExecuteCommandOnClosedConnectionErrorCode);
        Assert.Equal(1, await E2EWiremock.CountQueryRequestsAsync(wiremock, SimpleQueryRegex, ct).ConfigureAwait(false));
    }
}
