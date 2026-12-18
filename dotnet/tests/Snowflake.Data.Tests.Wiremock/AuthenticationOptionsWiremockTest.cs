using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class AuthenticationOptionsWiremockTest
{
    private const int OldDriverMissingPropertyCode = 270006;
    private const int OldDriverUnknownAuthenticatorCode = 270011;

    private readonly ITestOutputHelper _output;

    public AuthenticationOptionsWiremockTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeFact]
    public async Task ShouldRequireUserForExternalBrowserAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/external_browser_authenticator_request_forbidden.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock, "authenticator=externalbrowser", "client_store_temporary_credential=false", "disableretry=true"));

        if (BehaviorDifference.OldDriverOnly("BD#external-browser-requires-user"))
        {
            var oldException = DbExceptionAssert.Throws(connection.Open);
            Assert.Contains("403 (Forbidden)", oldException.Message, StringComparison.Ordinal);
            return;
        }

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.MissingParameter);
        Assert.Contains("Required property user is not provided", exception.Message, StringComparison.Ordinal);
        Assert.Empty(await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldTreatAnyHttpsAuthenticatorAsNativeOktaAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(ct).ConfigureAwait(false);
        await wiremock.AddMappingAsync(
            "auth/authenticator_request_okta.json",
            new Dictionary<string, string> { ["{{OKTA_BASE_URL}}"] = $"http://localhost:{wiremock.HttpPort}/okta" },
            ct).ConfigureAwait(false);
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionString(wiremock, "authenticator=https://sso.snowflake.com/"));

        if (BehaviorDifference.OldDriverOnly("BD#native-okta-any-https-authenticator"))
        {
            var oldException = DbExceptionAssert.Throws(connection.Open, errorCode: OldDriverUnknownAuthenticatorCode);
            Assert.Contains("Unknown authenticator: https://sso.snowflake.com/", oldException.Message, StringComparison.Ordinal);
            return;
        }

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);
        Assert.Contains("sso.snowflake.com", exception.Message, StringComparison.Ordinal);
        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Contains(requests, request => request.Url.StartsWith("/session/authenticator-request", StringComparison.Ordinal));
    }

    [SnowflakeFact]
    public async Task ShouldNotRequireOauthScopeOrRoleAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/oauth_client_credentials_token_without_scope.json", "auth/login_success_any.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock,
                "authenticator=OAUTH_CLIENT_CREDENTIALS",
                "OAUTHCLIENTID=test-client-id",
                "OAUTHCLIENTSECRET=test-client-secret",
                $"OAUTHTOKENREQUESTURL=http://localhost:{wiremock.HttpPort}/oauth/token-request",
                "poolingEnabled=false"));

        if (BehaviorDifference.OldDriverOnly("BD#oauth-scope-or-role-not-required"))
        {
            var oldException = DbExceptionAssert.Throws(connection.Open, errorCode: OldDriverMissingPropertyCode);
            Assert.Contains("Required property OAUTHSCOPE or ROLE is not provided", oldException.Message, StringComparison.Ordinal);
            return;
        }

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal("mock_client_credentials_access_token", login.GetProperty("TOKEN").GetString());
    }

    [SnowflakeFact]
    public async Task ShouldSendUserAsLoginNameWithPreAcquiredOauthTokenAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(ct, "auth/login_success_any.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock, "authenticator=oauth", "token=fake.jwt.token", "user=test_user", "poolingEnabled=false"));

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal("test_user", login.GetProperty("LOGIN_NAME").GetString());
    }

    [SnowflakeFact]
    public async Task ShouldLogInWithPasswordWhenAuthenticatorIsUnsetAndPrivateKeyIsSetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(ct, "auth/login_success_any.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionString(wiremock, "private_key=not-a-key", "poolingEnabled=false"));

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal("test_password", login.GetProperty("PASSWORD").GetString());
        Assert.False(login.TryGetProperty("TOKEN", out _));
    }
}
