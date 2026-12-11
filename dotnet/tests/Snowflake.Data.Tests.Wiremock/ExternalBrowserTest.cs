using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class ExternalBrowserTest
{
    private const int SsoUrlGenerationFailedCode = 390511;
    private const int OldDriverInternalErrorCode = 270001;

    private readonly ITestOutputHelper _output;

    public ExternalBrowserTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should fail when authenticator-request returns forbidden
    [SnowflakeFact]
    public async Task ShouldFailWhenAuthenticatorRequestReturnsForbiddenAsync()
    {
        // Given Wiremock returns HTTP 403 for authenticator-request
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/external_browser_authenticator_request_forbidden.json").ConfigureAwait(false);
        using var connection = CreateExternalBrowserConnection(wiremock, "disableretry=true");

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.AuthenticationError, oldDriverErrorCode: OldDriverInternalErrorCode);

        // Then Connection fails with authenticator error
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            Assert.Contains("HTTP 403 Forbidden from Snowflake during Snowflake authenticator-request", exception.Message, StringComparison.Ordinal);
        else
            Assert.Contains("403 (Forbidden)", exception.Message, StringComparison.Ordinal);
    }

    // Scenario: should fail when authenticator-request returns logical failure
    [SnowflakeFact]
    public async Task ShouldFailWhenAuthenticatorRequestReturnsLogicalFailureAsync()
    {
        // Given Wiremock returns success false for authenticator-request
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/external_browser_authenticator_request_logical_failure.json").ConfigureAwait(false);
        using var connection = CreateExternalBrowserConnection(wiremock);

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        // Then Connection fails with authenticator error
        Assert.Contains("External browser authentication is not enabled for this account", exception.Message, StringComparison.Ordinal);
    }

    // Scenario: should fail when authenticator-request reports SSO URL generation failure
    [SnowflakeFact]
    public async Task ShouldFailWhenAuthenticatorRequestReportsSsoUrlGenerationFailureAsync()
    {
        // Given Wiremock returns SSO URL generation failure for authenticator-request
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct, "auth/external_browser_authenticator_request_sso_url_error.json").ConfigureAwait(false);
        using var connection = CreateExternalBrowserConnection(wiremock);

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.AuthenticationError, oldDriverErrorCode: SsoUrlGenerationFailedCode);

        // Then Connection fails with error 390511
        Assert.Contains("SSO URL generation failed in External browser's SAML Request flow", exception.Message, StringComparison.Ordinal);
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            Assert.Contains("code: 390511", exception.Message, StringComparison.Ordinal);
    }

    private ISnowflakeDbConnection CreateExternalBrowserConnection(WiremockClient wiremock, params string[] extraSettings) =>
        CreateConnection(
            _output,
            E2EWiremock.BuildHttpConnectionStringWithoutCredentials(
                wiremock,
                new[] { "authenticator=externalbrowser", "user=test_user", "client_store_temporary_credential=false" }
                    .Concat(extraSettings)
                    .ToArray()));
}
