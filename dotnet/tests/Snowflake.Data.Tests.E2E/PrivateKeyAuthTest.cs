using System.Text;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public sealed class PrivateKeyAuthTest : IDisposable
{
    private const int OldDriverMissingPropertyCode = 270006;
    private const int OldDriverInvalidConnectionStringCode = 270008;
    private const int OldDriverInternalErrorCode = 270001;
    private const int OldDriverPrivateKeyReadErrorCode = 270052;

    private readonly ITestOutputHelper _output;
    private readonly string? _user;
    private readonly string? _encryptedKey;
    private readonly string? _unencryptedKey;
    private readonly string _keyPassword = string.Empty;
    private readonly TemporaryFile? _encryptedKeyFile;

    public PrivateKeyAuthTest(ITestOutputHelper output)
    {
        _output = output;
        ParametersReader.Init(output);
        _user = ParametersReader.Get("SNOWFLAKE_TEST_USER");
        var configuredKey = ParametersReader.Get("SNOWFLAKE_TEST_PRIVATE_KEY_CONTENTS");
        var configuredPassword = ParametersReader.Get("SNOWFLAKE_TEST_PRIVATE_KEY_PASSWORD");
        if (configuredKey is { Length: > 0 } && configuredPassword is { Length: > 0 })
        {
            _encryptedKey = configuredKey;
            _keyPassword = configuredPassword;
        }
        else if (configuredKey is { Length: > 0 })
        {
            _unencryptedKey = configuredKey;
            if (PrivateKeyPem.IsSupported)
            {
                _keyPassword = $"ud-test-{Guid.NewGuid():N}";
                _encryptedKey = PrivateKeyPem.EncryptRsaToPkcs8(configuredKey, _keyPassword);
            }
        }

        if (_encryptedKey is not null)
            _encryptedKeyFile = new TemporaryFile(_encryptedKey, ".p8");
    }

    public void Dispose() => _encryptedKeyFile?.Dispose();

    // Scenario: should authenticate using private file with password
    [SnowflakeFact]
    public void ShouldAuthenticateUsingPrivateFileWithPassword()
    {
        // Given Authentication is set to JWT and private file with password is provided
        var keyFile = RequireEncryptedKeyFile();
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=SNOWFLAKE_JWT",
            $"user={_user}",
            $"private_key_file={keyFile}",
            $"private_key_pwd={_keyPassword}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should authenticate using unencrypted private key file
    [SnowflakeFact]
    public void ShouldAuthenticateUsingUnencryptedPrivateKeyFile()
    {
        // Given Authentication is set to JWT and an unencrypted private key file is provided (no password)
        using var unencryptedKeyFile = new TemporaryFile(RequireUnencryptedKey(), ".p8");
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=SNOWFLAKE_JWT",
            $"user={_user}",
            $"private_key_file={unencryptedKeyFile.Path}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should fail JWT authentication when invalid private key provided
    [SnowflakeFact]
    public void ShouldFailJwtAuthenticationWhenInvalidPrivateKeyProvided()
    {
        // Given Authentication is set to JWT and invalid private key file is provided
        var missingKeyFile = Path.Combine(Path.GetTempPath(), $"ud_test_{Guid.NewGuid():N}.p8");
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=SNOWFLAKE_JWT",
            "user=authtest_user",
            $"private_key_file={missingKeyFile}"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.AuthenticationError, OldDriverInternalErrorCode, OldDriverPrivateKeyReadErrorCode);

        // Then There is error returned
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Could not read private key file");
        else
            AssertMessageContains(exception, "Could not find file");
    }

    // Scenario: should fail JWT authentication when no private file provided
    [SnowflakeFact]
    public void ShouldFailJwtAuthenticationWhenNoPrivateFileProvided()
    {
        // Given Authentication is set to JWT
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=SNOWFLAKE_JWT",
            "user=authtest_user"));

        // When Trying to Connect with no private file provided
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.MissingParameter, OldDriverInvalidConnectionStringCode);

        // Then There is error returned
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Required property private_key is not provided");
        else
            AssertMessageContains(exception, "Missing required PRIVATE_KEY_FILE or PRIVATE_KEY");
    }

    // Scenario: should authenticate using private_key as base64 string
    [SnowflakeFact]
    public void ShouldAuthenticateUsingPrivateKeyAsBase64String()
    {
        // Given Authentication is set to JWT and private key is provided as base64-encoded string
        RequireEncryptedKeyFile();
        var base64Key = Convert.ToBase64String(Encoding.UTF8.GetBytes(_encryptedKey!));
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=SNOWFLAKE_JWT",
            $"user={_user}",
            $"private_key=\"{base64Key}\"",
            $"private_key_pwd={_keyPassword}"));

        if (BehaviorDifference.OldDriverOnly("BD#private-key-accepts-base64"))
        {
            DbExceptionAssert.Throws(connection.Open, errorCode: OldDriverPrivateKeyReadErrorCode);
            return;
        }

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should authenticate using private_key as pem string
    [SnowflakeFact]
    public void ShouldAuthenticateUsingPrivateKeyAsPemString()
    {
        // Given Authentication is set to JWT and private key is provided as plaintext PEM
        RequireEncryptedKeyFile();
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            "authenticator=SNOWFLAKE_JWT",
            $"user={_user}",
            $"private_key=\"{_encryptedKey}\"",
            $"private_key_pwd={_keyPassword}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should automatically update authenticator to JWT if key pair params present
    [SnowflakeFact]
    public void ShouldAutomaticallyUpdateAuthenticatorToJwtIfKeyPairParamsPresent()
    {
        // Given private key or private key file is provided and authenticator is not explicitly set
        var keyFile = RequireEncryptedKeyFile();
        using var connection = CreateConnection(_output, LiveConnectionString(
            _output,
            $"user={_user}",
            $"private_key_file={keyFile}",
            $"private_key_pwd={_keyPassword}"));

        if (BehaviorDifference.OldDriverOnly("BD#key-pair-authenticator-inferred"))
        {
            var exception = DbExceptionAssert.Throws(connection.Open, errorCode: OldDriverMissingPropertyCode);
            AssertMessageContains(exception, "Required property PASSWORD is not provided");
            return;
        }

        // When Trying to Connect
        connection.Open();

        // Then Connector changes authenticator to JWT and login is successful and simple query can be executed
        AssertSimpleQuerySucceeds(connection);
    }

    // Scenario: should fail JWT authentication when private key password is wrong
    [SnowflakeFact]
    public void ShouldFailJwtAuthenticationWhenPrivateKeyPasswordIsWrong()
    {
        // Given Authentication is set to JWT and an encrypted private key file is provided with the wrong password
        var keyFile = RequireEncryptedKeyFile();
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=SNOWFLAKE_JWT",
            "user=authtest_user",
            $"private_key_file={keyFile}",
            "private_key_pwd=wrong_password"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.AuthenticationError, OldDriverPrivateKeyReadErrorCode);

        // Then There is error returned
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "The passphrase is wrong, or the key is damaged");
        else
            AssertMessageContains(exception, "Could not read private key");
    }

    // Scenario: should fail JWT authentication when invalid private_key PEM string provided
    [SnowflakeFact]
    public void ShouldFailJwtAuthenticationWhenInvalidPrivateKeyPemStringProvided()
    {
        // Given Authentication is set to JWT and invalid private_key PEM string is provided
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "authenticator=SNOWFLAKE_JWT",
            "user=authtest_user",
            "private_key=\"-----BEGIN PRIVATE KEY-----\nnot-a-key\n-----END PRIVATE KEY-----\""));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(
            connection.Open, ConnectionFailureKind.AuthenticationError, OldDriverPrivateKeyReadErrorCode);

        // Then There is error returned
        if (BehaviorDifference.NewDriverOnly("BD#auth-validation-error-messages"))
            AssertMessageContains(exception, "Malformed PEM");
        else
            AssertMessageContains(exception, "Could not read private key");
    }

    private string RequireEncryptedKeyFile()
    {
        RequireKeyPairUser();
        Skip.When(_encryptedKeyFile is null, "needs an encrypted test key; encrypting an unencrypted one needs .NET 5 or later");
        return _encryptedKeyFile!.Path;
    }

    private string RequireUnencryptedKey()
    {
        RequireKeyPairUser();
        if (_unencryptedKey is not null)
            return _unencryptedKey;
        Skip.When(_encryptedKey is null || !PrivateKeyPem.IsSupported, "decrypting the test key needs .NET 5 or later");
        return PrivateKeyPem.DecryptRsaToPkcs8(_encryptedKey!, _keyPassword);
    }

    private void RequireKeyPairUser() =>
        Skip.When(
            string.IsNullOrEmpty(_user) || (_encryptedKey is null && _unencryptedKey is null),
            "SNOWFLAKE_TEST_PRIVATE_KEY_CONTENTS and SNOWFLAKE_TEST_USER are required");
}
