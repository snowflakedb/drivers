using Snowflake.Data.Tests.E2E.AuthBrowser;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Collection(AuthBrowserCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "AuthBrowser")]
public sealed class OauthTest
{
    private readonly ITestOutputHelper _output;

    public OauthTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: oauth should authenticate with pre acquired access token
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task OauthShouldAuthenticateWithPreAcquiredAccessTokenAsync()
    {
        // Given Authentication is set to legacy OAUTH and a pre-acquired OAuth access token is supplied via `token=`
        var connectionString = await PreAcquiredTokenConnectionStringAsync("OAUTH", TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var connection = CreateConnection(_output, connectionString);

        // When Trying to Connect
        await connection.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: oauth should authenticate using authorization code flow
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task OauthShouldAuthenticateUsingAuthorizationCodeFlowAsync()
    {
        // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with a valid client id / secret
        var client = AuthorizationCodeClient.Require(_output);
        using var connection = CreateConnection(_output, client.ConnectionString(_output, storeTemporaryCredential: false));

        // When Trying to Connect (this will spawn the local-loopback HTTP listener and `xdg-open`/`open`/`ShellExecute` the IdP login URL unless a previously cached access token short-circuits the leg)
        await BrowserAutomation.OpenWithBrowserLoginAsync(
            connection, "internalOauthSnowflakeSuccess", client.User, client.Password, client.MfaSeed, TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: oauth should reuse cached access token without browser interaction
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task OauthShouldReuseCachedAccessTokenWithoutBrowserInteractionAsync()
    {
        // Given Authentication is set to OAUTH_AUTHORIZATION_CODE with client_store_temporary_credential=true and a token has been cached from a previous browser authentication
        var client = AuthorizationCodeClient.Require(_output);
        var connectionString = client.ConnectionString(_output, storeTemporaryCredential: true);
        using (var first = CreateConnection(_output, connectionString))
        {
            await BrowserAutomation.OpenWithBrowserLoginAsync(
                first, "internalOauthSnowflakeSuccess", client.User, client.Password, client.MfaSeed, TestContext.Current.CancellationToken).ConfigureAwait(false);
            AssertSimpleQuerySucceeds(first);
        }

        // When Trying to Connect without browser interaction
        using var second = CreateConnection(_output, connectionString);
        await second.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertSimpleQuerySucceeds(second);
    }

    // Scenario: oauth should authenticate using client credentials flow
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task OauthShouldAuthenticateUsingClientCredentialsFlowAsync()
    {
        // Given Authentication is set to OAUTH_CLIENT_CREDENTIALS with a valid client id / secret and an external IdP token URL. Snowflake's GS does not mint CC tokens, so `oauth_token_request_url` is required up-front.
        ParametersReader.Init(_output);
        var clientId = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_EXTERNAL_CLIENT_ID");
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            $"user={clientId}",
            $"OAUTHCLIENTID={clientId}",
            $"OAUTHCLIENTSECRET={AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_EXTERNAL_CLIENT_SECRET")}",
            $"OAUTHTOKENREQUESTURL={AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_TOKEN_URL")}",
            "poolingEnabled=false"));

        // When Trying to Connect
        await connection.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: oauth should authenticate using lowercase oauth authenticator
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task OauthShouldAuthenticateUsingLowercaseOauthAuthenticatorAsync()
    {
        // Given Authentication is set to lowercase oauth and a valid pre-acquired OAuth access token is supplied via TOKEN
        var connectionString = await PreAcquiredTokenConnectionStringAsync("oauth", TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var connection = CreateConnection(_output, connectionString);

        // When Trying to Connect
        await connection.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    private async Task<string> PreAcquiredTokenConnectionStringAsync(string authenticator, CancellationToken cancellationToken)
    {
        ParametersReader.Init(_output);
        var user = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_USER");
        var token = await OauthAccessToken.RetrieveAsync(
            AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_TOKEN_URL"),
            AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_CLIENT_ID"),
            AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_OAUTH_CLIENT_SECRET"),
            user,
            AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_PASSWORD"),
            AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_ROLE"),
            cancellationToken).ConfigureAwait(false);
        return LiveConnectionString(_output, $"authenticator={authenticator}", $"user={user}", $"token={token}", "poolingEnabled=false");
    }

    private sealed class AuthorizationCodeClient
    {
        private AuthorizationCodeClient(string user, string password, string mfaSeed, string clientId, string clientSecret, string redirectUri)
        {
            User = user;
            Password = password;
            MfaSeed = mfaSeed;
            ClientId = clientId;
            ClientSecret = clientSecret;
            RedirectUri = redirectUri;
        }

        internal string User { get; }

        internal string Password { get; }

        internal string MfaSeed { get; }

        private string ClientId { get; }

        private string ClientSecret { get; }

        private string RedirectUri { get; }

        internal static AuthorizationCodeClient Require(ITestOutputHelper output)
        {
            ParametersReader.Init(output);
            return new AuthorizationCodeClient(
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_USER"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_PASSWORD"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_MFA_SEED"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_CLIENT_ID"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_CLIENT_SECRET"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OAUTH_SNOWFLAKE_REDIRECT_URI"));
        }

        internal string ConnectionString(ITestOutputHelper output, bool storeTemporaryCredential) =>
            LiveConnectionString(
                output,
                "authenticator=OAUTH_AUTHORIZATION_CODE",
                $"user={User}",
                $"OAUTHCLIENTID={ClientId}",
                $"OAUTHCLIENTSECRET={ClientSecret}",
                $"OAUTHREDIRECTURI={RedirectUri}",
                $"client_store_temporary_credential={(storeTemporaryCredential ? "true" : "false")}",
                "poolingEnabled=false");
    }
}
