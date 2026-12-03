using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public sealed class UserPasswordTest
{
    private const int IncorrectUsernameOrPasswordCode = 390100;

    private readonly ITestOutputHelper _output;
    private readonly string? _user;
    private readonly string? _password;

    public UserPasswordTest(ITestOutputHelper output)
    {
        _output = output;
        ParametersReader.Init(output);
        _user = ParametersReader.Get("SNOWFLAKE_TEST_USER");
        _password = ParametersReader.Get("SNOWFLAKE_TEST_PASSWORD");
    }

    // Scenario: should authenticate using username and password
    [SnowflakeFact]
    public void ShouldAuthenticateUsingUsernameAndPassword()
    {
        // Given Authentication is set to default (snowflake) with valid username and password
        RequireUserWithoutMfa();
        using var connection = CreateConnection(_output, LiveConnectionString(_output, $"user={_user}", $"password={_password}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should authenticate using explicit snowflake authenticator
    [SnowflakeFact]
    public void ShouldAuthenticateUsingExplicitSnowflakeAuthenticator()
    {
        // Given Authentication is explicitly set to snowflake with valid username and password
        RequireUserWithoutMfa();
        using var connection = CreateConnection(
            _output,
            LiveConnectionString(_output, "authenticator=snowflake", $"user={_user}", $"password={_password}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should fail authentication when wrong password is provided
    [SnowflakeFact]
    public void ShouldFailAuthenticationWhenWrongPasswordIsProvided()
    {
        // Given Authentication is set to default with valid username and wrong password
        RequireUserWithoutMfa();
        using var connection = CreateConnection(_output, LiveConnectionString(_output, $"user={_user}", "password=wrong_password"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open,
            ConnectionFailureKind.LoginError,
            oldDriverErrorCode: IncorrectUsernameOrPasswordCode,
            newDriverVendorCode: IncorrectUsernameOrPasswordCode);

        // Then There is error returned
        AssertMessageContains(exception, "Incorrect username or password was specified");
    }

    private void RequireUserWithoutMfa()
    {
        Skip.When(
            !string.Equals(Environment.GetEnvironmentVariable("SF_TEST_NO_MFA"), "true", StringComparison.Ordinal),
            "requires SF_TEST_NO_MFA=true and a test user without MFA");
        Skip.When(string.IsNullOrEmpty(_user) || string.IsNullOrEmpty(_password), "SNOWFLAKE_TEST_USER and SNOWFLAKE_TEST_PASSWORD are required");
    }
}
