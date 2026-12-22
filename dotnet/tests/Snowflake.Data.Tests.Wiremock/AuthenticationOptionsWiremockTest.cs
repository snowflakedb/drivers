using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class AuthenticationOptionsWiremockTest
{
    private const int OldDriverMissingPropertyCode = 270006;
    private const int OldDriverUnknownAuthenticatorCode = 270011;
    private const string QuotedEmptySecondaryRoles = "secondary_roles=\"\"";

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

    [SnowflakeTheory]
    [InlineData("test\"with'quotations{}", "test\"with'quotations{}")]
    [InlineData("\"test\"\"with'quotations{}\"", "test\"with'quotations{}")]
    [InlineData("'\"lead\"'", "\"lead\"")]
    public async Task ShouldPreserveLiteralQuotesInLoginPasswordAsync(string passwordValue, string expectedPassword)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "session/logout_success.json").ConfigureAwait(false);
        using var connection = CreateConnection(_output, E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
            wiremock, "user=test_user", $"password={passwordValue}", "poolingEnabled=false"));

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal(expectedPassword, login.GetProperty("PASSWORD").GetString());
    }

    [SnowflakeTheory]
    [InlineData("all", "ALL")]
    [InlineData("Default", "DEFAULT")]
    public async Task ShouldUppercaseSecondaryRolesInLoginRequestAsync(string value, string expected)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "session/logout_success.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output, E2EWiremock.BuildHttpConnectionString(wiremock, $"secondary_roles={value}", "poolingEnabled=false"));

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal(expected, login.GetProperty("SECONDARY_ROLES").GetString());
    }

    [SnowflakeTheory]
    [InlineData((string?)null)]
    [InlineData("secondary_roles=")]
    [InlineData(QuotedEmptySecondaryRoles)]
    public async Task ShouldOmitSecondaryRolesFromLoginRequestAsync(string? setting)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/login_success_any.json", "session/logout_success.json").ConfigureAwait(false);
        string[] extraSettings = setting is null ? ["poolingEnabled=false"] : [setting, "poolingEnabled=false"];
        using var connection = CreateConnection(_output, E2EWiremock.BuildHttpConnectionString(wiremock, extraSettings));

        await connection.OpenAsync(ct).ConfigureAwait(false);

        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        if (setting == QuotedEmptySecondaryRoles && BehaviorDifference.OldDriverOnly("BD#quoted-empty-secondary-roles-sent-in-login"))
        {
            Assert.True(login.TryGetProperty("SECONDARY_ROLES", out _));
            return;
        }

        Assert.False(login.TryGetProperty("SECONDARY_ROLES", out _));
    }
}
