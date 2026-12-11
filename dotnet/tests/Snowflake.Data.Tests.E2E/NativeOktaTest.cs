using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public sealed class NativeOktaTest
{
    private readonly ITestOutputHelper _output;

    public NativeOktaTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should authenticate using native okta
    [SnowflakeFact]
    public void ShouldAuthenticateUsingNativeOkta()
    {
        // Given Okta authentication is configured with valid credentials
        var okta = OktaParameters.Require(_output);
        using var connection = CreateConnection(_output, okta.ConnectionString(okta.Url, okta.Password));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should fail native okta authentication with wrong credentials
    [SnowflakeFact]
    public void ShouldFailNativeOktaAuthenticationWithWrongCredentials()
    {
        // Given Okta authentication is configured with wrong password
        var okta = OktaParameters.Require(_output);
        using var connection = CreateConnection(_output, okta.ConnectionString(okta.Url, "wrong_password_12345"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        // Then Connection fails with authentication error
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "rejected credentials");
    }

    // Scenario: should fail native okta authentication with wrong okta url
    [SnowflakeFact]
    public void ShouldFailNativeOktaAuthenticationWithWrongOktaUrl()
    {
        // Given Okta authentication is configured with invalid okta url
        var okta = OktaParameters.Require(_output);
        using var connection = CreateConnection(_output, okta.ConnectionString("https://invalid.okta.com", okta.Password));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        // Then Connection fails with authentication error
        Assert.Matches("not accepted by your Snowflake account configuration|does not match configured Okta URL", exception.Message);
    }

    private sealed class OktaParameters
    {
        private OktaParameters(string account, string host, string user, string password, string url)
        {
            Account = account;
            Host = host;
            User = user;
            Password = password;
            Url = url;
        }

        internal string Account { get; }

        internal string Host { get; }

        internal string User { get; }

        internal string Password { get; }

        internal string Url { get; }

        internal static OktaParameters Require(ITestOutputHelper output)
        {
            Skip.When(
                string.IsNullOrEmpty(Environment.GetEnvironmentVariable("JENKINS_URL")),
                "native Okta tests need VPN access to the preprod account (run on Jenkins)");
            ParametersReader.Init(output);
            var account = ParametersReader.Get("SNOWFLAKE_TEST_OKTA_ACCOUNT");
            var host = ParametersReader.Get("SNOWFLAKE_TEST_OKTA_HOST");
            var user = ParametersReader.Get("SNOWFLAKE_TEST_OKTA_USER");
            var password = ParametersReader.Get("SNOWFLAKE_TEST_OKTA_PASSWORD");
            var url = ParametersReader.Get("SNOWFLAKE_TEST_OKTA_URL");
            Skip.When(
                new[] { account, host, user, password, url }.Any(string.IsNullOrEmpty),
                "SNOWFLAKE_TEST_OKTA_ACCOUNT, _HOST, _USER, _PASSWORD and _URL are required");
            return new OktaParameters(account!, host!, user!, password!, url!);
        }

        internal string ConnectionString(string authenticator, string password) =>
            $"account={Account};host={Host};user={User};password={password};authenticator={authenticator};role=PUBLIC";
    }
}
