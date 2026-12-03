using System.Security;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public sealed class AuthenticationOptionsTest
{
    private const int OldDriverMissingPropertyCode = 270006;

    private readonly ITestOutputHelper _output;

    public AuthenticationOptionsTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeFact]
    public void ShouldRejectBasicAuthenticatorWithPrivateKey()
    {
        using var keyFile = new TemporaryFile("unused", ".p8");
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=snowflake",
            "user=authtest_user",
            $"private_key_file={keyFile.Path}"));

        if (BehaviorDifference.OldDriverOnly("BD#basic-authenticator-rejects-private-key"))
        {
            var oldException = DbExceptionAssert.Throws(connection.Open, errorCode: OldDriverMissingPropertyCode);
            AssertMessageContains(oldException, "Required property PASSWORD is not provided");
            return;
        }

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);
        AssertMessageContains(exception, "Cannot specify basic authenticator together with private key parameters");
    }

    [SnowflakeFact]
    public void ShouldRejectInlinePrivateKeyNextToPrivateKeyFile()
    {
        ParametersReader.Init(_output);
        var user = ParametersReader.Get("SNOWFLAKE_TEST_USER");
        var encryptedKey = ParametersReader.Get("SNOWFLAKE_TEST_PRIVATE_KEY_CONTENTS");
        Skip.When(string.IsNullOrEmpty(user) || string.IsNullOrEmpty(encryptedKey), "SNOWFLAKE_TEST_PRIVATE_KEY_CONTENTS and SNOWFLAKE_TEST_USER are required");
        using var keyFile = new TemporaryFile(encryptedKey!, ".p8");
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=SNOWFLAKE_JWT",
            $"user={user}",
            $"private_key_file={keyFile.Path}",
            $"private_key_pwd={ParametersReader.Get("SNOWFLAKE_TEST_PRIVATE_KEY_PASSWORD")}",
            "private_key=not-a-key"));

        if (BehaviorDifference.OldDriverOnly("BD#private-key-and-file-conflict"))
        {
            connection.Open();
            AssertSimpleQuerySucceeds(connection);
            return;
        }

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);
        AssertMessageContains(exception, "Both 'private_key' and 'private_key_file' are set");
    }

    [SnowflakeFact]
    public void ShouldRejectPlainHttpOauthTokenEndpoint()
    {
        Skip.OnOldDriver("BD#oauth-endpoint-requires-https", "the old driver only warns and sends the token request");
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=OAUTH_CLIENT_CREDENTIALS",
            "OAUTHCLIENTID=test-client-id",
            "OAUTHCLIENTSECRET=test-client-secret",
            "OAUTHTOKENREQUESTURL=http://idp.snowflake.com/oauth/token"));

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);

        AssertMessageContains(exception, "OAuth endpoint must use https");
    }

    [SnowflakeFact]
    public void ShouldAuthenticateWithTokenSetAsSecureString()
    {
        ParametersReader.Init(_output);
        var pat = ParametersReader.Get("SNOWFLAKE_TEST_PAT");
        Skip.When(string.IsNullOrEmpty(pat), "SNOWFLAKE_TEST_PAT is required");
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=programmatic_access_token",
            $"user={ParametersReader.Get("SNOWFLAKE_TEST_USER")}"));
        using var token = ToSecureString(pat!);

        if (BehaviorDifference.NewDriverOnly("BD#secure-string-credentials-not-supported"))
        {
            Assert.Throws<NotImplementedException>(() => connection.Token = token);
            return;
        }

        connection.Token = token;
        connection.Open();

        AssertSimpleQuerySucceeds(connection);
    }

    private static SecureString ToSecureString(string value)
    {
        var secure = new SecureString();
        foreach (var character in value)
            secure.AppendChar(character);
        secure.MakeReadOnly();
        return secure;
    }
}
