using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class OauthTest
{
    private const int OldDriverMissingPropertyCode = 270006;
    private const int OldDriverUnknownAuthenticatorCode = 270011;
    private const string AccessToken = "fake.jwt.token";
    private const string TokenRequestUrl = "https://idp.snowflake.com/oauth/token";

    private readonly ITestOutputHelper _output;

    public OauthTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should fail OAUTH_CLIENT_CREDENTIALS when client_id is missing
    [SnowflakeFact]
    public void ShouldFailOauthClientCredentialsWhenClientIdIsMissing()
    {
        // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS without oauth_client_id
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            "OAUTHCLIENTSECRET=test-client-secret",
            $"OAUTHTOKENREQUESTURL={TokenRequestUrl}",
            "role=PUBLIC"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverMissingPropertyCode);

        // Then Connection fails with a missing-parameter error citing oauth_client_id
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Configuration validation failed (1 issue(s)): oauth_client_id: Missing required parameter 'oauth_client_id'");
        else
            AssertMessageContains(exception, "Required property OAUTHCLIENTID is not provided");
    }

    // Scenario: should fail OAUTH_CLIENT_CREDENTIALS when client_secret is missing
    [SnowflakeFact]
    public void ShouldFailOauthClientCredentialsWhenClientSecretIsMissing()
    {
        // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS without oauth_client_secret
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            "OAUTHCLIENTID=test-client-id",
            $"OAUTHTOKENREQUESTURL={TokenRequestUrl}",
            "role=PUBLIC"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverMissingPropertyCode);

        // Then Connection fails with a missing-parameter error citing oauth_client_secret
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Configuration validation failed (1 issue(s)): oauth_client_secret: Missing required parameter 'oauth_client_secret'");
        else
            AssertMessageContains(exception, "Required property OAUTHCLIENTSECRET is not provided");
    }

    // Scenario: should fail OAUTH_CLIENT_CREDENTIALS when token_request_url is missing
    [SnowflakeFact]
    public void ShouldFailOauthClientCredentialsWhenTokenRequestUrlIsMissing()
    {
        // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS without oauth_token_request_url
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            "OAUTHCLIENTID=test-client-id",
            "OAUTHCLIENTSECRET=test-client-secret",
            "role=PUBLIC"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverMissingPropertyCode);

        // Then Connection fails with a missing-parameter error citing oauth_token_request_url
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Configuration validation failed (1 issue(s)): oauth_token_request_url: Missing required parameter 'oauth_token_request_url'");
        else
            AssertMessageContains(exception, "Required property OAUTHTOKENREQUESTURL is not provided");
    }

    // Scenario: should forward AUTHENTICATOR=OAUTH with TOKEN to core
    [SnowflakeFact]
    public async Task ShouldForwardAuthenticatorOauthWithTokenToCoreAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(ct, "auth/login_success_any.json").ConfigureAwait(false);

        // Given Authentication is set to legacy OAUTH with a pre-acquired access token
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock, "authenticator=OAUTH", $"token={AccessToken}", "poolingEnabled=false"));

        // When Trying to Connect
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Then The wrapper forwards the token to sf_core without raising a missing-parameter error for it
        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal("OAUTH", login.GetProperty("AUTHENTICATOR").GetString(), ignoreCase: true);
        Assert.Equal(AccessToken, login.GetProperty("TOKEN").GetString());
    }

    // Scenario: should fail AUTHENTICATOR=OAUTH when TOKEN is missing
    [SnowflakeFact]
    public void ShouldFailAuthenticatorOauthWhenTokenIsMissing()
    {
        // Given Authentication is set to legacy OAUTH without a TOKEN
        using var connection = CreateConnection(_output, ValidationConnectionString("authenticator=OAUTH"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverMissingPropertyCode);

        // Then Connection fails with a missing-parameter error citing token
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Missing required parameter 'token' (or 'token_file_path') for OAuth authentication");
        else
            AssertMessageContains(exception, "Required property TOKEN is not provided");
    }

    // Scenario: should accept lowercase oauth authenticator value
    [SnowflakeFact]
    public async Task ShouldAcceptLowercaseOauthAuthenticatorValueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(ct, "auth/login_success_any.json").ConfigureAwait(false);

        // Given Authentication is set to lowercase oauth with a TOKEN
        using var connection = CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock, "authenticator=oauth", $"token={AccessToken}", "poolingEnabled=false"));

        // When Trying to Connect
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Then The wrapper does not reject the AUTHENTICATOR value as unknown
        var login = await E2EWiremock.GetSingleLoginRequestDataAsync(wiremock, ct).ConfigureAwait(false);
        Assert.Equal("OAUTH", login.GetProperty("AUTHENTICATOR").GetString(), ignoreCase: true);
    }

    // Scenario: should fail when AUTHENTICATOR is an unknown OAuth-like value
    [SnowflakeFact]
    public void ShouldFailWhenAuthenticatorIsAnUnknownOauthLikeValue()
    {
        // Given Authentication is set to a typo of an OAuth flow name
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_AUTHORIZATION_TYPO",
            "user=authtest_user",
            "password=test_password"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.InvalidParameterValue, OldDriverUnknownAuthenticatorCode);

        // Then Connection fails with an authenticator-related error
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Invalid authenticator 'OAUTH_AUTHORIZATION_TYPO'");
        else
            AssertMessageContains(exception, "Unknown authenticator: oauth_authorization_typo");
    }

    // Scenario: should not echo OAUTH_CLIENT_SECRET in diagnostics
    [SnowflakeFact]
    public void ShouldNotEchoOauthClientSecretInDiagnostics()
    {
        // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS with a distinctive client secret literal
        const string ClientSecret = "ud-dotnet-distinctive-client-secret-7f3a";
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            "OAUTHCLIENTID=test-client-id",
            $"OAUTHCLIENTSECRET={ClientSecret}",
            "role=PUBLIC"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverMissingPropertyCode);

        // Then No diagnostic record contains the literal client secret
        Assert.DoesNotContain(ClientSecret, exception.ToString(), StringComparison.Ordinal);
    }
}
