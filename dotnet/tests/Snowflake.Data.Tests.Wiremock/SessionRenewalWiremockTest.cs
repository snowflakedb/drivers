extern alias OldDriver;
using System.Data.Common;
using System.Text.RegularExpressions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;
using static Snowflake.Data.Tests.E2E.QueryResultLookup;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class SessionRenewalWiremockTest
{
    private const string LoginSessionToken = "mock_session_token";
    private const string LoginMasterToken = "mock_master_token";
    private const string RenewedSessionToken = "renewed-session-token";
    private const string RenewedMasterToken = "renewed-master-token";
    private const string RenewedTokenResult = "authenticated with renewed token";
    private const string SecondRenewedTokenResult = "authenticated with second renewed token";
    private const int MasterTokenExpiredCode = 390114;
    private const int SessionExpiredCode = 390112;
    private const string ConnectionFailureSqlState = "08001";
    private const string QueryId = "01b2c3d4-0000-0000-0000-000000000011";
    private static readonly Regex RequestId = new("[?&]requestId=([^&]+)");
    private readonly ITestOutputHelper _output;

    public SessionRenewalWiremockTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldRenewTheSessionAndRetrySubmissionWithTheSameRequestIdAsync(bool useAsync)
    {
        const string sql = "SELECT 'renew on submit'";
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/query_390112_with_login_session_token.json",
            "session/token_request_renew_success.json",
            "session/query_success_with_renewed_token.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);

        Assert.Equal(RenewedTokenResult, await ExecuteScalarAsync(connection, sql, useAsync, ct).ConfigureAwait(false));

        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        var submissions = requests.Where(request => IsSubmissionOf(request, sql)).ToArray();
        Assert.Equal(2, submissions.Length);
        Assert.Contains(LoginSessionToken, submissions[0].Authorization);
        Assert.Contains(RenewedSessionToken, submissions[1].Authorization);
        var requestId = RequestId.Match(submissions[0].Url).Groups[1].Value;
        Assert.True(Guid.TryParse(requestId, out _), submissions[0].Url);
        Assert.Equal(requestId, RequestId.Match(submissions[1].Url).Groups[1].Value);
        Assert.Contains(LoginMasterToken, Assert.Single(requests, IsRenewalRequest).Authorization);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldKeepTheRenewedSessionTokenForLaterQueriesAsync(bool useAsync)
    {
        const string laterSql = "SELECT 'after renewal'";
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/query_390112_with_login_session_token.json",
            "session/token_request_renew_success.json",
            "session/query_success_with_renewed_token.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal(RenewedTokenResult, await ExecuteScalarAsync(connection, "SELECT 'renew on submit'", useAsync, ct).ConfigureAwait(false));

        Assert.Equal(RenewedTokenResult, await ExecuteScalarAsync(connection, laterSql, useAsync, ct).ConfigureAwait(false));

        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Contains(RenewedSessionToken, Assert.Single(requests, request => IsSubmissionOf(request, laterSql)).Authorization);
        Assert.Single(requests, IsRenewalRequest);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldRenewAgainWithTheRenewedMasterTokenAsync(bool useAsync)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/query_390112_with_login_session_token.json",
            "session/token_request_renew_success.json",
            "session/renewed_session_token_expires_then_renew_again.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal(RenewedTokenResult, await ExecuteScalarAsync(connection, "SELECT 'first renewal'", useAsync, ct).ConfigureAwait(false));

        var result = await ExecuteScalarAsync(connection, "SELECT 'second renewal'", useAsync, ct).ConfigureAwait(false);

        Assert.Equal(SecondRenewedTokenResult, result);
        var renewals = (await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false))
            .Where(IsRenewalRequest).ToArray();
        Assert.Equal(2, renewals.Length);
        Assert.Contains(LoginMasterToken, renewals[0].Authorization);
        Assert.Contains(RenewedMasterToken, renewals[1].Authorization);
        Assert.Contains($"\"oldSessionToken\":\"{RenewedSessionToken}\"", renewals[1].Body.Replace(" ", string.Empty));
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldRenewTheSessionWhileWaitingForAQueryResultAsync(bool useAsync)
    {
        const string sql = "SELECT 'renew on poll'";
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/poll_390112_then_renew_then_success.json",
            "session/token_request_renew_success.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);

        Assert.Equal(RenewedTokenResult, await ExecuteScalarAsync(connection, sql, useAsync, ct).ConfigureAwait(false));

        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Single(requests, request => IsSubmissionOf(request, sql));
        AssertResultPollsSwitchedToTheRenewedToken(requests);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldRenewTheSessionWhenFetchingResultsByQueryIdAsync(bool useAsync)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/poll_390112_then_renew_then_success.json",
            "session/token_request_renew_success.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();

        using var reader = await ReadResultsAsync(command, useAsync, ct).ConfigureAwait(false);

        Assert.True(reader.Read());
        Assert.Equal(RenewedTokenResult, reader.GetString(0));
        Assert.False(reader.Read());
        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        Assert.DoesNotContain(requests, IsUserQuerySubmission);
        AssertResultPollsSwitchedToTheRenewedToken(requests);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldThrowWhenTheServerRefusesRenewalOfAnExpiredSubmissionAsync(bool useAsync)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/query_390112_with_login_session_token.json",
            "session/token_request_gs_390114.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);

        var thrown = await Record.ExceptionAsync(() => ExecuteScalarAsync(connection, "SELECT 'renewal refused'", useAsync, ct))
            .ConfigureAwait(false);

        AssertRenewalRefused(thrown);
        Assert.Single(await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false), IsRenewalRequest);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldThrowWhenTheServerRefusesRenewalWhileFetchingResultsByQueryIdAsync(bool useAsync)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/poll_390112_then_renew_then_success.json",
            "session/token_request_gs_390114.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();

        var thrown = await Record.ExceptionAsync(() => ReadResultsAsync(command, useAsync, ct)).ConfigureAwait(false);

        AssertRenewalRefused(thrown);
        Assert.Single(await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false), IsRenewalRequest);
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldThrowWhenTheSessionStaysExpiredAfterRenewalAsync(bool useAsync)
    {
        Skip.OnOldDriver(
            "BD#old-driver-session-expiry-retries-without-limit",
            "the old driver renews and resubmits without a limit while the server keeps returning 390112");
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await StartAsync(ct,
            "session/query_390112_always.json",
            "session/token_request_renew_always_success.json").ConfigureAwait(false);
        using var connection = await OpenAsync(wiremock, ct).ConfigureAwait(false);

        var thrown = await Record.ExceptionAsync(() => ExecuteScalarAsync(connection, "SELECT 'still expired'", useAsync, ct))
            .ConfigureAwait(false);

        AssertSnowflakeDbException(thrown, SessionExpiredCode, ConnectionFailureSqlState);
        Assert.Single(await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false), IsRenewalRequest);
    }

    private static Task<WiremockClient> StartAsync(CancellationToken cancellationToken, params string[] sessionMappings) =>
        E2EWiremock.StartWithMappingsAsync(cancellationToken,
            ["auth/login_success_any.json", "session/logout_success.json", .. sessionMappings]);

    private async Task<ISnowflakeDbConnection> OpenAsync(WiremockClient wiremock, CancellationToken cancellationToken)
    {
        var connection = CreateConnection(_output, E2EWiremock.BuildHttpConnectionString(wiremock, "poolingEnabled=false"));
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static async Task<object?> ExecuteScalarAsync(
        ISnowflakeDbConnection connection, string sql, bool useAsync, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        return useAsync ? await command.ExecuteScalarAsync(cancellationToken).ConfigureAwait(false) : command.ExecuteScalar();
    }

    private static Task<DbDataReader> ReadResultsAsync(DbCommand command, bool useAsync, CancellationToken cancellationToken) =>
        useAsync
            ? GetResultsFromQueryIdAsync(command, QueryId, cancellationToken)
            : Task.FromResult(GetResultsFromQueryId(command, QueryId));

    private static void AssertResultPollsSwitchedToTheRenewedToken(IReadOnlyList<RecordedRequest> requests)
    {
        var polls = requests.Where(request => request.Method == "GET"
            && request.Url.StartsWith($"/queries/{QueryId}/result", StringComparison.Ordinal)).ToArray();
        Assert.Equal(2, polls.Length);
        Assert.Contains(LoginSessionToken, polls[0].Authorization);
        Assert.Contains(RenewedSessionToken, polls[1].Authorization);
        Assert.Contains(LoginMasterToken, Assert.Single(requests, IsRenewalRequest).Authorization);
    }

    private static void AssertRenewalRefused(Exception? thrown) =>
        AssertSnowflakeDbException(thrown, MasterTokenExpiredCode,
            BehaviorDifference.OldDriverOnly("BD#renewal-refusal-reports-connection-sql-state") ? string.Empty : ConnectionFailureSqlState);

    private static void AssertSnowflakeDbException(Exception? thrown, int errorCode, string sqlState)
    {
        Assert.NotNull(thrown);
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var old = Assert.IsType<OldSnowflakeDbException>(thrown);
            Assert.Equal((errorCode, sqlState), (old.ErrorCode, old.SqlState));
        }
        else
        {
            var current = Assert.IsAssignableFrom<NewSnowflakeDbException>(thrown);
            Assert.Equal((errorCode, sqlState), (current.ErrorCode, current.SqlState));
        }
    }

    private static bool IsSubmissionOf(RecordedRequest request, string sql) =>
        IsUserQuerySubmission(request) && request.Body.Contains(sql, StringComparison.Ordinal);

    private static bool IsUserQuerySubmission(RecordedRequest request) =>
        request.Method == "POST"
        && request.Url.StartsWith("/queries/v1/query-request", StringComparison.Ordinal)
        && !request.Body.Contains("ALTER SESSION SET DOTNET_QUERY_RESULT_FORMAT", StringComparison.Ordinal);

    private static bool IsRenewalRequest(RecordedRequest request) =>
        request.Method == "POST" && request.Url.StartsWith("/session/token-request", StringComparison.Ordinal);
}
