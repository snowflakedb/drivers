extern alias OldDriver;
using System.Data.Common;
using System.Text.RegularExpressions;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;
using NewCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewConnectionException = Snowflake.Data.Client.SnowflakeConnectionException;
using OldCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class SessionGoneWiremockTest
{
    private const string ResultQueryId = "01b2c3d4-0000-0000-0000-000000000021";
    private const string StatusQueryId = "01b2c3d4-0000-0000-0000-000000000022";
    private const string Sql = "SELECT 'session gone'";
    private const int SessionGoneCode = 390111;
    private readonly ITestOutputHelper _output;

    public SessionGoneWiremockTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeTheory]
    [InlineData("execute", false)]
    [InlineData("execute", true)]
    [InlineData("result", false)]
    [InlineData("result", true)]
    [InlineData("status", false)]
    [InlineData("status", true)]
    public async Task ShouldReportSessionGoneWithoutRenewingAsync(string operation, bool useAsync)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "session/logout_success.json", "session/query_session_gone.json").ConfigureAwait(false);
        using var connection = CreateConnection(_output, E2EWiremock.BuildHttpConnectionString(wiremock));
        await connection.OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = Sql;

        var exception = await Record.ExceptionAsync(() => operation switch
        {
            "execute" when useAsync => command.ExecuteScalarAsync(ct),
            "execute" => Task.FromResult(command.ExecuteScalar()),
            "result" => ReadResultsAsync(command, useAsync, ct),
            "status" => ReadStatusAsync(command, useAsync, ct),
            _ => throw new ArgumentOutOfRangeException(nameof(operation), operation, "Unknown query operation."),
        }).ConfigureAwait(false);

        AssertSessionGone(exception);
        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Single(requests, request => IsRequestFor(request, operation));
        Assert.DoesNotContain(requests, request => request.Url.StartsWith("/session/token-request", StringComparison.Ordinal));
    }

    private static void AssertSessionGone(Exception? exception)
    {
        Assert.NotNull(exception);
        if (BehaviorDifference.OldDriverOnly("BD#typed-exception-subclasses"))
        {
            var old = Assert.IsType<OldDbException>(exception);
            Assert.Equal(SessionGoneCode, old.ErrorCode);
            Assert.Null(old.SqlState);
        }
        else
        {
            var current = Assert.IsType<NewConnectionException>(exception);
            Assert.Equal(SessionGoneCode, current.ErrorCode);
            Assert.Null(current.SqlState);
        }
    }

    private static bool IsRequestFor(RecordedRequest request, string operation) => operation switch
    {
        "execute" => request.Method == "POST"
            && request.Url.StartsWith("/queries/v1/query-request", StringComparison.Ordinal)
            && request.Body.Contains(Sql, StringComparison.Ordinal),
        "result" => request.Method == "GET"
            && request.Url.StartsWith($"/queries/{ResultQueryId}/result", StringComparison.Ordinal),
        // sf_core sends `/monitoring/queries//{id}`; the old driver sends a single slash.
        "status" => request.Method == "GET"
            && Regex.IsMatch(request.Url, $"^/monitoring/queries/+{StatusQueryId}"),
        _ => throw new ArgumentOutOfRangeException(nameof(operation), operation, "Unknown query operation."),
    };

    private static async Task ReadResultsAsync(DbCommand command, bool useAsync, CancellationToken cancellationToken)
    {
        using var reader = useAsync
            ? await GetResultsFromQueryIdAsync(command, ResultQueryId, cancellationToken).ConfigureAwait(false)
            : GetResultsFromQueryId(command, ResultQueryId);
    }

    private static DbDataReader GetResultsFromQueryId(DbCommand cmd, string queryId) => cmd switch
    {
        OldCommand old => old.GetResultsFromQueryId(queryId),
        NewCommand current => current.GetResultsFromQueryId(queryId),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static Task<DbDataReader> GetResultsFromQueryIdAsync(DbCommand cmd, string queryId, CancellationToken cancellationToken) => cmd switch
    {
        OldCommand old => old.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        NewCommand current => current.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };


    private static Task ReadStatusAsync(DbCommand command, bool useAsync, CancellationToken cancellationToken) => command switch
    {
        OldCommand old when useAsync => old.GetQueryStatusAsync(StatusQueryId, cancellationToken),
        OldCommand old => Task.FromResult(old.GetQueryStatus(StatusQueryId)),
        NewCommand current when useAsync => current.GetQueryStatusAsync(StatusQueryId, cancellationToken),
        NewCommand current => Task.FromResult(current.GetQueryStatus(StatusQueryId)),
        _ => throw new InvalidOperationException($"Unexpected command type {command.GetType()}"),
    };
}
