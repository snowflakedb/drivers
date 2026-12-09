using System.Runtime.InteropServices;
using Microsoft.Extensions.Logging;
using NSubstitute;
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
                ["account"] = "myacc",
                ["user"] = "u",
                ["password"] = "p",
                ["APPLICATION"] = DriverMetadata.ProcessName,
                ["VALIDATE_DEFAULT_PARAMETERS"] = "true",
                ["CLIENT_STORE_TEMPORARY_CREDENTIAL"] = RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false",
            },
            options);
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
