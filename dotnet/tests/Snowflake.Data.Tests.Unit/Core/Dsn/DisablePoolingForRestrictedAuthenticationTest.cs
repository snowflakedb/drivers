using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DisablePoolingForRestrictedAuthenticationTest
{
    private const int PoolingDisabledEventId = 2012;
    private const int PoolingNotRecommendedEventId = 2013;

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly DsnParamStore _store;

    public DisablePoolingForRestrictedAuthenticationTest()
    {
        _store = new DsnParamStore(_logger);
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("externalbrowser", null, null)]
    [InlineData("EXTERNALBROWSER", null, null)]
    [InlineData("oauth_authorization_code", null, null)]
    [InlineData("OAuth_Authorization_Code", null, null)]
    [InlineData("snowflake_jwt", "/tmp/key.p8", null)]
    [InlineData("SNOWFLAKE_JWT", "/tmp/key.p8", null)]
    [InlineData("snowflake_jwt", "/tmp/key.p8", "")]
    public void PoolingIsOffWhenKeyIsAbsentForRestrictedAuthenticator(string authenticator, string? keyFile, string? keyPassword)
    {
        Set(authenticator, keyFile, keyPassword);

        Assert.False(Read(true));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("externalbrowser", null, null)]
    [InlineData("snowflake_jwt", "/tmp/key.p8", null)]
    [InlineData("oauth_authorization_code", null, null)]
    public void ExplicitlyEnabledPoolingStaysOnWithWarning(string authenticator, string? keyFile, string? keyPassword)
    {
        Set(authenticator, keyFile, keyPassword);
        _store.SetValue("POOLINGENABLED", "true");

        Assert.True(Read(true));
        AssertLogged(LogLevel.Warning, PoolingNotRecommendedEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, null, null)]
    [InlineData("snowflake", null, null)]
    [InlineData("snowflake_jwt", null, null)]
    [InlineData("snowflake_jwt", "", null)]
    [InlineData("snowflake_jwt", "/tmp/key.p8", "secret")]
    public void UnrestrictedAuthenticationKeepsPoolingValueWithoutLogging(string? authenticator, string? keyFile, string? keyPassword)
    {
        Set(authenticator, keyFile, keyPassword);

        Assert.True(Read(true));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 0);
        AssertLogged(LogLevel.Warning, PoolingNotRecommendedEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("oauth")]
    [InlineData("programmatic_access_token")]
    public void PoolingIsOffWhenTheTokenIsReadFromAFile(string? authenticator)
    {
        Set(authenticator, null, null);
        _store.SetValue("token_file_path", "/snowflake/session/token");

        Assert.False(Read(true));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 1);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExplicitlyEnabledPoolingWithATokenFileStaysOnWithWarning()
    {
        Set("oauth", null, null);
        _store.SetValue("TOKEN_FILE_PATH", "/snowflake/session/token");
        _store.SetValue("POOLINGENABLED", "true");

        Assert.True(Read(true));
        AssertLogged(LogLevel.Warning, PoolingNotRecommendedEventId, 1);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnEmptyTokenFilePathKeepsPooling()
    {
        Set("oauth", null, null);
        _store.SetValue("token_file_path", string.Empty);

        Assert.True(Read(true));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyPoolingValueCountsAsAbsent()
    {
        Set("externalbrowser", null, null);
        _store.SetValue("POOLINGENABLED", "");

        Assert.False(Read(true));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 1);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisabledPoolingStaysDisabledWithoutLogging()
    {
        Set("externalbrowser", null, null);
        _store.SetValue("POOLINGENABLED", "false");

        Assert.False(Read(false));
        AssertLogged(LogLevel.Information, PoolingDisabledEventId, 0);
        AssertLogged(LogLevel.Warning, PoolingNotRecommendedEventId, 0);
    }

    private bool Read(bool read) =>
        DisablePoolingForRestrictedAuthentication.Instance.OnRead(new DsnParamContext("POOLINGENABLED", null, _logger), _store, read);

    private void Set(string? authenticator, string? keyFile, string? keyPassword)
    {
        SetIfPresent("AUTHENTICATOR", authenticator);
        SetIfPresent("PRIVATE_KEY_FILE", keyFile);
        SetIfPresent("PRIVATE_KEY_PWD", keyPassword);
    }

    private void SetIfPresent(string key, string? value)
    {
        if (value is not null)
            _store.SetValue(key, value);
    }

    private void AssertLogged(LogLevel level, int eventId, int times) =>
        _logger.Received(times).Log(
            level,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
}
