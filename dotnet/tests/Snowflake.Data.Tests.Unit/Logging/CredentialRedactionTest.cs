using Microsoft.Extensions.Logging;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Logging;

[Collection("CustomLogger")]
[Trait("Category", "Interop")]
[Trait("Category", "Logging")]
public sealed class CredentialRedactionTest : IDisposable
{
    private const string FailedLoginPassword = "fail_login_password_secret";

    private readonly MockedLoginServer _server;
    private readonly ILogger _previous;

    public CredentialRedactionTest(MockedLoginServer server)
    {
        _server = server;
        _previous = CustomLoggerHolder.Current;
    }

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeTheory]
    [InlineData("user=test_user;password=test_password", "test_password")]
    [InlineData("user=test_user;authenticator=oauth;token=oauth_redaction_token_secret", "oauth_redaction_token_secret")]
    [InlineData(
        "user=test_user;authenticator=programmatic_access_token;token=pat_redaction_token_secret",
        "pat_redaction_token_secret")]
    public async Task TraceCaptureNeverContainsAuthSecretsAsync(string extraSettings, string secret)
    {
        var logger = new RecordingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(logger);

        await _server.OpenConnectionAsync(extraSettings, TestContext.Current.CancellationToken).ConfigureAwait(false);

        var secrets = MockedLoginServer.ForbiddenSecrets.Concat([secret]);
        Assert.Contains(logger.Events, evt => evt.Level == LogLevel.Debug);
        Assert.DoesNotContain(
            logger.Events,
            evt => secrets.Any(s => evt.Message.Contains(s, StringComparison.Ordinal)));
    }

    [SnowflakeFact]
    public async Task FailedLoginDoesNotLeakPasswordInExceptionOrLogsAsync()
    {
        var logger = new RecordingLogger { MinLevel = LogLevel.Trace };
        SnowflakeDbLoggerConfig.SetCustomLogger(logger);

        var exception = await Assert.ThrowsAsync<ServiceException>(() =>
                _server.OpenConnectionAsync(
                    $"user=wiremock_login_failure_390100;password={FailedLoginPassword}",
                    TestContext.Current.CancellationToken))
            .ConfigureAwait(false);

        Assert.True(exception.Error.HasVendorCode);
        Assert.Equal(390100, exception.Error.VendorCode);
        Assert.DoesNotContain(FailedLoginPassword, exception.Message, StringComparison.Ordinal);
        Assert.DoesNotContain(
            logger.Events,
            evt => evt.Message.Contains(FailedLoginPassword, StringComparison.Ordinal));
    }
}
