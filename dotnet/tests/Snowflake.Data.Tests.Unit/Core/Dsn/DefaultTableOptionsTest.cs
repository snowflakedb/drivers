using System.Runtime.InteropServices;
using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

/// <summary>The options the default parameter table sends to sf_core for a connection string.</summary>
[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DefaultTableOptionsTest
{
    private const int InsecureSchemeEventId = 2017;
    private const int InvalidBooleanParameterIgnoredEventId = 2018;
    private const int PrivateKeyIgnoredForFileEventId = 2019;
    private const int ConsoleLoginNotSupportedEventId = 2020;
    private const int DeprecatedParameterEventId = 2021;

    private readonly ILogger _logger = Substitute.For<ILogger>();

    public DefaultTableOptionsTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsetParametersGetTheOldDriverDefaults()
    {
        var options = Options("account=myacc;user=u;password=p");

        Assert.Equal(
            new Dictionary<string, string>
            {
                ["ACCOUNT"] = "myacc",
                ["USER"] = "u",
                ["password"] = "p",
                ["APPLICATION"] = DriverMetadata.ProcessName,
                ["LOGIN_TIMEOUT"] = "300",
                ["VALIDATE_DEFAULT_PARAMETERS"] = "true",
                ["CLIENT_STORE_TEMPORARY_CREDENTIAL"] = RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false",
            },
            options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", "300")]
    [InlineData("login_timeout=60", "60")]
    [InlineData("login_timeout=1500ms", "2")]
    [InlineData("login_timeout=2m", "120")]
    [InlineData("login_timeout=0", "0")]
    [InlineData("connection_timeout=100", "100")]
    [InlineData("connection_timeout=600", "300")]
    [InlineData("connection_timeout=0", "0")]
    [InlineData("retry_timeout=500", "500")]
    [InlineData("retry_timeout=100", "300")]
    [InlineData("login_timeout=500;connection_timeout=100", "100")]
    [InlineData("login_timeout=30;connection_timeout=100", "30")]
    [InlineData("login_timeout=0;connection_timeout=100", "100")]
    [InlineData("login_timeout=500;retry_timeout=400", "400")]
    [InlineData("login_timeout=\"\";connection_timeout=100", "100")]
    public void LoginTimeoutIsTheSmallestSetValueInSeconds(string timeouts, string expected)
    {
        var options = Options($"account=myacc;{timeouts}");

        Assert.Equal(expected, options["login_timeout"]);
        Assert.DoesNotContain(options.Keys, key => key.Equals("connection_timeout", StringComparison.OrdinalIgnoreCase));
        Assert.DoesNotContain(options.Keys, key => key.Equals("retry_timeout", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", 0)]
    [InlineData("retry_timeout=500", 1)]
    [InlineData("retry_timeout=", 0)]
    [InlineData("retry_timeout=\"\"", 0)]
    [InlineData("login_timeout=60;connection_timeout=100", 0)]
    public void RetryTimeoutLogsDeprecationWarning(string timeouts, int warnings)
    {
        Options($"account=myacc;{timeouts}");

        AssertLogged(DeprecatedParameterEventId, warnings);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RetryTimeoutSetThroughBuilderLogsDeprecationWarningOnce()
    {
        var handler = new DsnHandler(DsnParamsRegistry.Instance, _logger);
        var builder = new SnowflakeDbConnectionStringBuilder(handler) { ["account"] = "myacc", ["retry_timeout"] = "500" };
        var reparsed = new SnowflakeDbConnectionStringBuilder(handler) { ConnectionString = builder.ConnectionString };

        Options(reparsed.ConnectionString);

        AssertLogged(DeprecatedParameterEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("connection_timeout=0", -1, "0")]
    [InlineData("login_timeout=1500ms", 1500, "2")]
    public void LoginTimeoutReadsAsTimeoutAndIsSentInWholeSeconds(string timeouts, int milliseconds, string expected)
    {
        var handler = new DsnHandler(DsnParamsRegistry.Instance, _logger);
        var store = new DsnParamStore(_logger);
        handler.Load($"account=myacc;{timeouts}", store);

        var read = handler.Resolve(store).Read(DsnParamsRegistry.LoginTimeout);

        Assert.Equal(milliseconds < 0 ? Timeout.InfiniteTimeSpan : TimeSpan.FromMilliseconds(milliseconds), read);
        Assert.Equal(expected, Options($"account=myacc;{timeouts}")["login_timeout"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringSendsNothing()
    {
        Assert.Empty(Options(string.Empty));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=myacc.us-east-1", "myacc", "myacc.us-east-1.snowflakecomputing.com")]
    [InlineData("account=myacc.us-east-1;host=", "myacc", "myacc.us-east-1.snowflakecomputing.com")]
    [InlineData("host= ;account=my_acc.eu-west-1.aws", "my_acc", "my_acc.eu-west-1.aws.snowflakecomputing.com")]
    [InlineData("host=h.snowflake.com;account=myacc.us-east-1", "myacc", "h.snowflake.com")]
    [InlineData("account=myacc.us-east-1;host=h.snowflake.com", "myacc", "h.snowflake.com")]
    public void AccountWithRegionIsCutAndKeepsRegionInHost(string connectionString, string account, string host)
    {
        var options = Options(connectionString);

        Assert.Equal(account, options["account"]);
        Assert.Equal(host, options["host"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=myacc")]
    [InlineData("account=myacc;host=")]
    [InlineData("account=myacc;host=  ")]
    public void AccountWithoutRegionLeavesHostToCore(string connectionString)
    {
        var options = Options(connectionString);

        Assert.Equal("myacc", options["account"]);
        Assert.False(options.ContainsKey("host"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(" true ", "true")]
    [InlineData("FALSE", "FALSE")]
    public void BooleanAllowUnderscoresInHostIsTrimmedAndSent(string value, string expected)
    {
        var options = Options($"account=myacc;allowUnderscoresInHost={value}");

        Assert.Equal(expected, options["allowunderscoresinhost"]);
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("1")]
    [InlineData("on")]
    public void InvalidAllowUnderscoresInHostIsDroppedWithWarning(string value)
    {
        var options = Options($"account=myacc;allowUnderscoresInHost={value}");

        Assert.False(options.ContainsKey("allowunderscoresinhost"));
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("validate_default_parameters", "yes")]
    [InlineData("validate_default_parameters", "1")]
    [InlineData("client_store_temporary_credential", "on")]
    [InlineData("client_store_temporary_credential", "0")]
    public void InvalidBooleanWithDefaultIsReplacedByDefaultWithWarning(string key, string value)
    {
        var expected = Options("account=myacc")[key];

        var options = Options($"account=myacc;{key}={value}");

        Assert.Equal(expected, options[key]);
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("1")]
    public void InvalidOAuthEnableSingleUseRefreshTokensIsDroppedWithWarning(string value)
    {
        var options = Options($"account=myacc;oauthEnableSingleUseRefreshTokens={value}");

        Assert.False(options.ContainsKey("oauthenablesingleuserefreshtokens"));
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("http", 1)]
    [InlineData("HTTPS", 1)]
    [InlineData("https", 0)]
    public void SchemeOtherThanHttpsLogsWarningAndIsSent(string scheme, int warnings)
    {
        var options = Options($"account=myacc;scheme={scheme}");

        Assert.Equal(scheme, options["scheme"]);
        AssertLogged(InsecureSchemeEventId, warnings);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SecondaryRolesAreUpperCased()
    {
        Assert.Equal("ALL", Options("account=myacc;secondary_roles=all")["secondary_roles"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("MyApp")]
    [InlineData("My.App-1_2")]
    public void ValidApplicationIsSent(string application)
    {
        Assert.Equal(application, Options($"account=myacc;application={application}")["application"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyApplicationSendsProcessName()
    {
        Assert.Equal(DriverMetadata.ProcessName, Options("account=myacc;application=")["application"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplicationOfFiftyOneCharactersIsSent()
    {
        var application = "A" + new string('a', 50);

        Assert.Equal(application, Options($"account=myacc;application={application}")["application"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplicationOfFiftyTwoCharactersFailsWithInvalidParameterValue()
    {
        var application = "A" + new string('a', 51);

        var exception = Assert.Throws<SnowflakeDriverException>(() => Options($"account=myacc;application={application}"));

        Assert.Equal(SFError.INVALID_CONNECTION_PARAMETER_VALUE, exception.Error);
        Assert.Equal([application, "APPLICATION"], exception.Args);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1app")]
    [InlineData("a")]
    [InlineData("my app")]
    public void InvalidApplicationFailsWithInvalidParameterValue(string application)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Options($"account=myacc;application={application}"));

        Assert.Equal(SFError.INVALID_CONNECTION_PARAMETER_VALUE, exception.Error);
        Assert.Equal([application, "APPLICATION"], exception.Args);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("validate_default_parameters= false", "validate_default_parameters", "false")]
    [InlineData("authenticator=externalbrowser", "authenticator", "externalbrowser")]
    [InlineData("client_store_temporary_credential=true ", "client_store_temporary_credential", "true")]
    [InlineData("oauthEnableSingleUseRefreshTokens= true", "oauthenablesingleuserefreshtokens", "true")]
    public void CallerValuesReplaceDefaults(string pair, string key, string expected)
    {
        Assert.Equal(expected, Options($"account=myacc;{pair}")[key]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=myacc;private_key=KEY;private_key_file=/k.p8")]
    [InlineData("account=myacc;private_key_file=/k.p8;private_key=KEY")]
    public void PrivateKeyFileWinsOverPrivateKey(string connectionString)
    {
        var options = Options(connectionString);

        Assert.Equal("/k.p8", options["private_key_file"]);
        Assert.False(options.ContainsKey("private_key"));
        AssertLogged(PrivateKeyIgnoredForFileEventId, 1);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PrivateKeyAloneIsSent()
    {
        Assert.Equal("KEY", Options("account=myacc;private_key=KEY")["private_key"]);
        AssertLogged(PrivateKeyIgnoredForFileEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("false", 1)]
    [InlineData(" FALSE ", 1)]
    [InlineData("true", 0)]
    public void DisableConsoleLoginIsNotSentAndFalseLogsWarning(string value, int warnings)
    {
        var options = Options($"account=myacc;disable_console_login={value}");

        Assert.False(options.ContainsKey("disable_console_login"));
        AssertLogged(ConsoleLoginNotSupportedEventId, warnings);
    }

    private Dictionary<string, string> Options(string connectionString)
    {
        var handler = new DsnHandler(DsnParamsRegistry.Instance, _logger);
        var store = new DsnParamStore(_logger);
        handler.Load(connectionString, store);
        return handler.ToCoreOptions(store).ToDictionary(option => option.Key, option => option.Value.StringValue, StringComparer.OrdinalIgnoreCase);
    }

    private void AssertLogged(int eventId, int times) =>
        _logger.Received(times).Log(
            LogLevel.Warning,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
}
