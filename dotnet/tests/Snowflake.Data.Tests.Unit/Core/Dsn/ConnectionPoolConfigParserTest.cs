using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class ConnectionPoolConfigParserTest
{
    private const int EmptyParameterUsesDefaultEventId = 2008;
    private const int ZeroTimeoutIsInfiniteEventId = 2009;
    private const int TimeoutRaisedToMinimumEventId = 2011;
    private const int PoolingDisabledForAuthenticationEventId = 2012;
    private const int IdleSessionWaitIsZeroEventId = 2015;
    private const int ConnectionTimeoutCappedByRetryTimeoutEventId = 2016;

    private static readonly ConnectionPoolConfig Defaults = new(
        MaxPoolSize: 10,
        MinPoolSize: 2,
        ChangedSession: ChangedSessionBehavior.Destroy,
        WaitingForIdleSessionTimeout: TimeSpan.FromSeconds(30),
        ExpirationTimeout: TimeSpan.FromHours(1),
        PoolingEnabled: true,
        ConnectionTimeout: TimeSpan.FromSeconds(300));

    private readonly ILogger _logger = Substitute.For<ILogger>();

    public ConnectionPoolConfigParserTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AbsentKeysUseDefaults()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("account=acct");

        Assert.Equal(Defaults, config);
        Assert.Equal(Defaults, ConnectionPoolConfigParser.Default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyValuesUseDefaults()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("maxPoolSize=\"\";minPoolSize=\"\";poolingEnabled=\"\"");

        Assert.Equal(Defaults, config);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PoolKeysWithoutAccountParseWithoutValidationOfOtherKeys()
    {
        Skip.OnOldDriver("BD#pool-lookup-connection-string-not-validated", "pins the new driver's behavior");

        var config = ConnectionPoolConfigParser.Instance.Parse("maxPoolSize=7");

        Assert.Equal(7, config.MaxPoolSize);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroIdleSessionWaitLogsWarning()
    {
        Parser().Parse("waitingForIdleSessionTimeout=0");

        AssertLogged(IdleSessionWaitIsZeroEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("maxPoolSize=\"\"", LogLevel.Warning, EmptyParameterUsesDefaultEventId)]
    [InlineData("connection_timeout=0", LogLevel.Warning, ZeroTimeoutIsInfiniteEventId)]
    [InlineData("retry_timeout=100", LogLevel.Warning, TimeoutRaisedToMinimumEventId)]
    [InlineData("connection_timeout=600;retry_timeout=400", LogLevel.Warning, ConnectionTimeoutCappedByRetryTimeoutEventId)]
    [InlineData("authenticator=externalbrowser", LogLevel.Information, PoolingDisabledForAuthenticationEventId)]
    [InlineData("authenticator=oauth_authorization_code", LogLevel.Information, PoolingDisabledForAuthenticationEventId)]
    public void ParseLogsEachReadEventOnce(string connectionString, LogLevel level, int eventId)
    {
        Parser().Parse(connectionString);

        AssertLogged(eventId, 1, level);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultsLogNoWarning()
    {
        Parser().Parse("account=acct");

        AssertLogged(IdleSessionWaitIsZeroEventId, 0);
        AssertLogged(ConnectionTimeoutCappedByRetryTimeoutEventId, 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SettingsAreReadFromStoreHandlerResolves()
    {
        var store = new DsnParamStore(NullLogger.Instance);
        var resolved = new DsnParamStore(NullLogger.Instance);
        resolved.SetValue("maxPoolSize", "6");
        var handler = Substitute.For<IDsnHandler>();
        handler.Resolve(Arg.Any<IReadOnlyDsnParamStore>()).Returns(new DsnParamStore(NullLogger.Instance));
        handler.Resolve(store).Returns(resolved);

        var parser = new ConnectionPoolConfigParser(handler, _logger);
        var config = parser.Parse(store);

        Assert.Equal(Defaults with { MaxPoolSize = 6 }, config);
        Assert.Equal(Defaults, parser.Config);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlerFailureReachesCaller()
    {
        var failure = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "rejected");
        var handler = Substitute.For<IDsnHandler>();
        handler.Resolve(Arg.Any<IReadOnlyDsnParamStore>()).Returns(_ => throw failure);

        var exception = Record.Exception(() => new ConnectionPoolConfigParser(handler, _logger).Parse(new DsnParamStore(NullLogger.Instance)));

        Assert.Same(failure, exception);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("on", true)]
    [InlineData("1", true)]
    [InlineData("OFF", false)]
    [InlineData("0", false)]
    public void PoolingEnabledAcceptsSameBooleanTokensAsCore(string raw, bool expected)
    {
        var config = ConnectionPoolConfigParser.Instance.Parse($"account=acct;poolingEnabled={raw}");

        Assert.Equal(expected, config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeysAndEnumValuesAreCaseInsensitive()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(
            "maxpoolsize=4;MINPOOLSIZE=0;changedSession=originalpool;poolingenabled=FALSE;expirationTimeout=2m;waitingForIdleSessionTimeout=1500ms;connection_timeout=12s");

        Assert.Equal(4, config.MaxPoolSize);
        Assert.Equal(0, config.MinPoolSize);
        Assert.Equal(ChangedSessionBehavior.OriginalPool, config.ChangedSession);
        Assert.False(config.PoolingEnabled);
        Assert.Equal(TimeSpan.FromMinutes(2), config.ExpirationTimeout);
        Assert.Equal(TimeSpan.FromMilliseconds(1500), config.WaitingForIdleSessionTimeout);
        Assert.Equal(TimeSpan.FromSeconds(12), config.ConnectionTimeout);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("Destroy", ChangedSessionBehavior.Destroy)]
    [InlineData("1", ChangedSessionBehavior.Destroy)]
    [InlineData("originalpool", ChangedSessionBehavior.OriginalPool)]
    [InlineData("0", ChangedSessionBehavior.OriginalPool)]
    public void ChangedSessionAcceptsNamesAndLegacyNumbers(string raw, ChangedSessionBehavior expected)
    {
        var config = ConnectionPoolConfigParser.Instance.Parse($"changedSession={raw}");

        Assert.Equal(expected, config.ChangedSession);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("15", 15)]
    [InlineData("15s", 15)]
    [InlineData("15S", 15)]
    [InlineData("2m", 120)]
    [InlineData("500ms", 0.5)]
    public void TimeoutsAcceptLegacyUnits(string raw, double seconds)
    {
        var config = ConnectionPoolConfigParser.Instance.Parse($"expirationTimeout={raw}");

        Assert.Equal(TimeSpan.FromSeconds(seconds), config.ExpirationTimeout);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NegativeExpirationAndConnectionTimeoutNeverElapse()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("expirationTimeout=-1;connection_timeout=-5s");

        Assert.Equal(Timeout.InfiniteTimeSpan, config.ExpirationTimeout);
        Assert.Equal(Timeout.InfiniteTimeSpan, config.ConnectionTimeout);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroConnectionTimeoutNeverElapses()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("connection_timeout=0");

        Assert.Equal(Timeout.InfiniteTimeSpan, config.ConnectionTimeout);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroIdleWaitIsKept()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("waitingForIdleSessionTimeout=0");

        Assert.Equal(TimeSpan.Zero, config.WaitingForIdleSessionTimeout);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("maxPoolSize=0", "Invalid value of parameter MAXPOOLSIZE.")]
    [InlineData("maxPoolSize=-1", "Invalid value of parameter MAXPOOLSIZE.")]
    [InlineData("maxPoolSize=abc", "Invalid value of parameter MAXPOOLSIZE.")]
    [InlineData("maxPoolSize=2147483648", "Invalid value of parameter MAXPOOLSIZE.")]
    [InlineData("minPoolSize=-1", "Invalid value of parameter MINPOOLSIZE.")]
    [InlineData("changedSession=recycle", "Invalid value of parameter CHANGEDSESSION.")]
    [InlineData("changedSession=2", "Invalid value of parameter CHANGEDSESSION.")]
    [InlineData("poolingEnabled=yes", "Invalid value of parameter POOLINGENABLED.")]
    [InlineData("poolingEnabled=no", "Invalid value of parameter POOLINGENABLED.")]
    [InlineData("expirationTimeout=1h", "Invalid value of parameter EXPIRATIONTIMEOUT.")]
    [InlineData("expirationTimeout=9999999999", "Invalid value of parameter EXPIRATIONTIMEOUT.")]
    [InlineData("waitingForIdleSessionTimeout=-1", "WAITINGFORIDLESESSIONTIMEOUT cannot be infinite.")]
    [InlineData("connection_timeout=1h", "Invalid value of parameter CONNECTION_TIMEOUT.")]
    [InlineData("retry_timeout=1h", "Invalid value of parameter RETRY_TIMEOUT.")]
    public void InvalidValuesNameKey(string connectionString, string message)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => ConnectionPoolConfigParser.Instance.Parse(connectionString));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal(message, Assert.Single(exception.Args));
        Assert.DoesNotContain(connectionString, exception.ToString(), StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MinPoolSizeAboveMaxPoolSizeNamesBothKeys()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() =>
            ConnectionPoolConfigParser.Instance.Parse("minPoolSize=5;maxPoolSize=4"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("MinPoolSize cannot be greater than MaxPoolSize.", Assert.Single(exception.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MinPoolSizeEqualToMaxPoolSizeIsAccepted()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("minPoolSize=4;maxPoolSize=4");

        Assert.Equal(4, config.MinPoolSize);
        Assert.Equal(4, config.MaxPoolSize);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("authenticator=externalbrowser")]
    [InlineData("authenticator=EXTERNALBROWSER")]
    [InlineData("authenticator=oauth_authorization_code")]
    [InlineData("authenticator=snowflake_jwt;private_key_file=/tmp/key.p8")]
    public void RestrictedAuthenticatorsDisablePoolingWhenKeyIsAbsent(string connectionString)
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(connectionString);

        Assert.False(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExplicitPoolingStaysEnabledForRestrictedAuthenticator()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("authenticator=externalbrowser;poolingEnabled=true");

        Assert.True(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeyPairWithPasswordKeepsPoolingDefault()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(
            "authenticator=snowflake_jwt;private_key_file=/tmp/key.p8;private_key_pwd=secret");

        Assert.True(config.PoolingEnabled);
        Assert.DoesNotContain("secret", config.ToString(), StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OAuthAuthorizationCodeWithPoolingAndNoUserFails()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() =>
            ConnectionPoolConfigParser.Instance.Parse("authenticator=oauth_authorization_code;poolingEnabled=true"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal(
            "You cannot enable pooling for oauth authorization code authentication without specifying a user in the connection string.",
            Assert.Single(exception.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OAuthAuthorizationCodeWithPoolingDisabledAndNoUserSucceeds()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("authenticator=oauth_authorization_code;poolingEnabled=false");

        Assert.False(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OAuthWithoutUserFailsBeforePoolSizeError()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() =>
            ConnectionPoolConfigParser.Instance.Parse(
                "authenticator=oauth_authorization_code;poolingEnabled=true;minPoolSize=5;maxPoolSize=4"));

        Assert.Equal(
            "You cannot enable pooling for oauth authorization code authentication without specifying a user in the connection string.",
            Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("connection_timeout=600", 300)]
    [InlineData("retry_timeout=100", 300)]
    [InlineData("connection_timeout=600;retry_timeout=100", 300)]
    [InlineData("connection_timeout=600;retry_timeout=0", 600)]
    [InlineData("connection_timeout=100", 100)]
    public void ConnectionTimeoutIsCappedByRetryTimeout(string connectionString, int seconds)
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(connectionString);

        Assert.Equal(TimeSpan.FromSeconds(seconds), config.ConnectionTimeout);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyKeyPairPasswordRestrictsPooling()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(
            "authenticator=snowflake_jwt;private_key_file=/tmp/key.p8;private_key_pwd=\"\"");

        Assert.False(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ExplicitFalseKeepsPoolingDisabledForRestrictedAuthenticator()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse("authenticator=externalbrowser;poolingEnabled=false");

        Assert.False(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OAuthAuthorizationCodeWithPoolingAndUserSucceeds()
    {
        var config = ConnectionPoolConfigParser.Instance.Parse(
            "authenticator=oauth_authorization_code;poolingEnabled=true;user=alice");

        Assert.True(config.PoolingEnabled);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionStringThatCannotBeParsedNamesNoSecret()
    {
        const string connectionString = "password=\"hidden";

        var exception = Assert.Throws<SnowflakeDriverException>(() => ConnectionPoolConfigParser.Instance.Parse(connectionString));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.IsType<ArgumentException>(exception.InnerException);
        Assert.DoesNotContain("hidden", exception.ToString(), StringComparison.Ordinal);
        Assert.DoesNotContain(connectionString, Assert.Single(exception.Args).ToString(), StringComparison.Ordinal);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadsSettingsFromDsnStore()
    {
        var store = new DsnParamStore(NullLogger.Instance);
        store.SetValue("maxPoolSize", "4");
        store.SetValue("authenticator", "externalbrowser");

        var config = ConnectionPoolConfigParser.Instance.Parse(store);

        Assert.Equal(4, config.MaxPoolSize);
        Assert.False(config.PoolingEnabled);
    }

    private ConnectionPoolConfigParser Parser() => new(DsnHandler.Instance, _logger);

    private void AssertLogged(int eventId, int times, LogLevel level = LogLevel.Warning) =>
        _logger.Received(times).Log(
            level,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
}
