using Snowflake.Data.Tests.E2E.AuthBrowser;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Collection(AuthBrowserCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "AuthBrowser")]
public sealed class ExternalBrowserTest
{
    private readonly ITestOutputHelper _output;

    public ExternalBrowserTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should authenticate with external browser via Okta IdP
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task ShouldAuthenticateWithExternalBrowserViaOktaIdpAsync()
    {
        // Given External browser authentication is configured with valid Okta user
        ParametersReader.Init(_output);
        var login = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_USER");
        var password = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_PASSWORD");
        using var connection = CreateConnection(_output, ExternalBrowserConnectionString(login, storeTemporaryCredential: false));

        // When Trying to Connect with headless browser providing valid credentials
        await BrowserAutomation.OpenWithBrowserLoginAsync(connection, "success", login, password, null, TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should reuse cached ID token without browser interaction
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer)]
    public async Task ShouldReuseCachedIdTokenWithoutBrowserInteractionAsync()
    {
        // Given External browser authentication is configured with caching enabled and a token has been cached from a previous connection
        ParametersReader.Init(_output);
        var login = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_USER");
        var password = AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_OKTA_PASSWORD");
        var connectionString = ExternalBrowserConnectionString(login, storeTemporaryCredential: true);
        using (var first = CreateConnection(_output, connectionString))
        {
            await BrowserAutomation.OpenWithBrowserLoginAsync(first, "success", login, password, null, TestContext.Current.CancellationToken).ConfigureAwait(false);
            AssertSimpleQuerySucceeds(first);
        }

        // When Trying to Connect without browser interaction
        using var second = CreateConnection(_output, connectionString);
        await second.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(second);
    }

    private string ExternalBrowserConnectionString(string login, bool storeTemporaryCredential) =>
        LiveConnectionString(
            _output,
            "authenticator=EXTERNALBROWSER",
            $"user={login}",
            $"client_store_temporary_credential={(storeTemporaryCredential ? "true" : "false")}",
            "poolingEnabled=false");
}
