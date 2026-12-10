using Snowflake.Data.Tests.E2E.AuthBrowser;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Collection(AuthBrowserCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "AuthBrowser")]
public sealed class UserPasswordMfaTest
{
    private readonly ITestOutputHelper _output;

    public UserPasswordMfaTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should authenticate using username password and TOTP passcode
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer, retriesCount: RetriesCount.NoRetries)]
    public async Task ShouldAuthenticateUsingUsernamePasswordAndTotpPasscodeAsync()
    {
        // Given Authentication is set to username_password_mfa and user, password and passcode are provided
        var mfa = MfaUser.Require(_output);

        // When Trying to Connect
        using var connection = await TotpCodes.OpenWithTotpRetryAsync(
            _output, mfa.Seed, passcode => MfaConnectionString(mfa, mfa.Password, cacheMfaToken: false, $"passcode={passcode}"), TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should authenticate using username password with appended TOTP passcode
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer, retriesCount: RetriesCount.NoRetries)]
    public async Task ShouldAuthenticateUsingUsernamePasswordWithAppendedTotpPasscodeAsync()
    {
        // Given Authentication is set to username_password_mfa and user, password with appended passcode are provided and passcodeInPassword is set
        var mfa = MfaUser.Require(_output);

        // When Trying to Connect
        using var connection = await TotpCodes.OpenWithTotpRetryAsync(
            _output, mfa.Seed, passcode => MfaConnectionString(mfa, mfa.Password + passcode, cacheMfaToken: false, "passcodeInPassword=true"), TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should reuse cached MFA token without passcode
    [SnowflakeFact(SkipCondition.RunOnlyInAuthBrowserContainer, retriesCount: RetriesCount.NoRetries)]
    public async Task ShouldReuseCachedMfaTokenWithoutPasscodeAsync()
    {
        // Given Authentication is set to username_password_mfa and MFA token has been cached from a previous connection
        var mfa = MfaUser.Require(_output);
        using (var first = await TotpCodes.OpenWithTotpRetryAsync(
            _output, mfa.Seed, passcode => MfaConnectionString(mfa, mfa.Password, cacheMfaToken: true, $"passcode={passcode}"), TestContext.Current.CancellationToken).ConfigureAwait(false))
        {
            AssertSimpleQuerySucceeds(first);
        }

        // When Trying to Connect without passcode
        using var second = CreateConnection(_output, MfaConnectionString(mfa, mfa.Password, cacheMfaToken: true));
        await second.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(second);
    }

    private string MfaConnectionString(MfaUser mfa, string password, bool cacheMfaToken, params string[] settings) =>
        LiveConnectionString(
            _output,
            new[]
            {
                "authenticator=USERNAME_PASSWORD_MFA",
                $"user={mfa.User}",
                $"password={password}",
                $"client_store_temporary_credential={(cacheMfaToken ? "true" : "false")}",
                "poolingEnabled=false",
            }.Concat(settings).ToArray());

    private sealed class MfaUser
    {
        private MfaUser(string user, string password, string seed)
        {
            User = user;
            Password = password;
            Seed = seed;
        }

        internal string User { get; }

        internal string Password { get; }

        internal string Seed { get; }

        internal static MfaUser Require(ITestOutputHelper output)
        {
            ParametersReader.Init(output);
            return new MfaUser(
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_MFA_USER"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_MFA_PASSWORD"),
                AuthBrowserEnvironment.RequireParameter("SNOWFLAKE_TEST_MFA_SEED"));
        }
    }
}
