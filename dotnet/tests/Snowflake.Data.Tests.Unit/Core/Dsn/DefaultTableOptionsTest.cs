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
    private const int UnsupportedParameterIgnoredEventId = 2001;
    private const int InsecureSchemeEventId = 2017;
    private const int InvalidBooleanParameterIgnoredEventId = 2018;
    private const int PrivateKeyIgnoredForFileEventId = 2019;
    private const int ConsoleLoginNotSupportedEventId = 2020;
    private const int DeprecatedParameterEventId = 2021;
    private const int MaxHttpRetriesIsZeroEventId = 2022;
    private const int MaxHttpRetriesRaisedToMinimumEventId = 2023;
    private const int CertRevocationNativeUsesEnabledEventId = 2027;

    private readonly ILogger _logger = Substitute.For<ILogger>();

    public DefaultTableOptionsTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsetParametersGetOldDriverDefaults()
    {
        var options = Options("account=myacc;user=u;password=p");

        Assert.Equal(
            new Dictionary<string, string>
            {
                ["account"] = "myacc",
                ["user"] = "u",
                ["password"] = "p",
                ["application"] = DriverMetadata.ProcessName,
                ["login_timeout"] = "300",
                ["retry_max_attempts"] = "8",
                ["authentication_timeout"] = "120",
                ["cleanup_wait"] = "0",
                ["abort_request_timeout"] = "120",
                ["validate_default_parameters"] = "true",
                ["client_store_temporary_credential"] = RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false",
                ["crl_enable_disk_caching"] = "true",
                ["crl_enable_memory_caching"] = "true",
                ["crl_allow_certificates_without_crl_url"] = "false",
                ["crl_http_timeout"] = "10",
                ["crl_max_download_size"] = "20971520",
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
    [InlineData("login_timeout=600", "600")]
    [InlineData("login_timeout=60;connection_timeout=0", "60")]
    [InlineData("login_timeout=100ms", "1")]
    [InlineData("login_timeout=1100ms", "2")]
    public void LoginTimeoutIsSmallestSetValueInSeconds(string timeouts, string expected)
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

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", "8")]
    [InlineData("maxhttpretries=7", "8")]
    [InlineData("maxhttpretries=10", "11")]
    [InlineData("maxhttpretries=3", "8")]
    [InlineData("maxhttpretries=0", "2147483647")]
    [InlineData("maxhttpretries=-1", "2147483647")]
    [InlineData("maxhttpretries=2147483647", "2147483647")]
    [InlineData("maxhttpretries=\"\"", "8")]
    [InlineData("disableretry=true", "1")]
    [InlineData("disableretry=true;maxhttpretries=10", "1")]
    [InlineData("disableretry=false;maxhttpretries=10", "11")]
    [InlineData("disableretry=true;retry_max_attempts=4", "1")]
    [InlineData("retry_max_attempts=4", "4")]
    [InlineData("retry_max_attempts=4;maxhttpretries=10", "4")]
    public void RetryMaxAttemptsCountsAttemptsFromTheOldRetryKeys(string retries, string expected)
    {
        var options = Options($"account=myacc;{retries}");

        Assert.Equal(expected, options["retry_max_attempts"]);
        Assert.DoesNotContain(options.Keys, key => key.Equals("maxhttpretries", StringComparison.OrdinalIgnoreCase));
        Assert.DoesNotContain(options.Keys, key => key.Equals("disableretry", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", 0, 0)]
    [InlineData("maxhttpretries=7", 0, 0)]
    [InlineData("maxhttpretries=0", 1, 0)]
    [InlineData("maxhttpretries=3", 0, 1)]
    [InlineData("maxhttpretries=10", 0, 0)]
    [InlineData("maxhttpretries=-1", 0, 0)]
    public void MaxHttpRetriesLogsWarningsForZeroAndBelowTheMinimum(string retries, int zero, int raised)
    {
        Options($"account=myacc;{retries}");

        AssertLogged(MaxHttpRetriesIsZeroEventId, zero);
        AssertLogged(MaxHttpRetriesRaisedToMinimumEventId, raised);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("maxhttpretries=many")]
    [InlineData("disableretry=maybe")]
    [InlineData("forceretryon404=maybe")]
    public void InvalidRetryValueFailsWithInvalidConnectionString(string pair)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Options($"account=myacc;{pair}"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", null)]
    [InlineData("forceretryon404=false", null)]
    [InlineData("forceretryon404=true", "404")]
    [InlineData("forceretryon404=on", "404")]
    [InlineData("forceretryon404=true;retry_extra_status_codes=403", "403,404")]
    [InlineData("retry_extra_status_codes=403;forceretryon404=true", "403,404")]
    [InlineData("retry_extra_status_codes=404,403;forceretryon404=true", "404,403")]
    [InlineData("retry_extra_status_codes=403;forceretryon404=false", "403")]
    public void ForceRetryOn404AddsItToTheExtraStatusCodes(string pairs, string? expected)
    {
        var options = Options($"account=myacc;{pairs}");

        Assert.Equal(expected, options.TryGetValue("retry_extra_status_codes", out var codes) ? codes : null);
        Assert.DoesNotContain(options.Keys, key => key.Equals("forceretryon404", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", "120")]
    [InlineData("authenticator=externalbrowser", "120")]
    [InlineData("authenticator=externalbrowser;browser_response_timeout=10", "10")]
    [InlineData("authenticator=EXTERNALBROWSER;browser_response_timeout=0", "0")]
    [InlineData("authenticator=oauth_authorization_code;browser_response_timeout=45", "45")]
    [InlineData("authenticator=snowflake;browser_response_timeout=10", "120")]
    [InlineData("authenticator=https://okta.snowflake.com;browser_response_timeout=10", "300")]
    [InlineData("authenticator=https://okta.snowflake.com;login_timeout=40", "40")]
    [InlineData("authenticator=oauth_client_credentials;connection_timeout=50", "50")]
    [InlineData("authenticator=oauth_client_credentials;login_timeout=0", "2147483647")]
    [InlineData("authenticator=externalbrowser;browser_response_timeout=10;authentication_timeout=30", "30")]
    [InlineData("authenticator=https://okta.snowflake.com;authentication_timeout=30", "30")]
    public void AuthenticationTimeoutDependsOnTheAuthenticator(string pairs, string expected)
    {
        var options = Options($"account=myacc;{pairs}");

        Assert.Equal(expected, options["authentication_timeout"]);
        Assert.DoesNotContain(options.Keys, key => key.Equals("browser_response_timeout", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("browser_response_timeout=-1")]
    [InlineData("browser_response_timeout=soon")]
    public void InvalidBrowserResponseTimeoutFailsWithInvalidConnectionString(string pair)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Options($"account=myacc;{pair}"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", "0")]
    [InlineData("cleanup_wait=0", "-1")]
    [InlineData("cleanup_wait=2", "2")]
    [InlineData("cleanup_wait=1500ms", "2")]
    [InlineData("cleanup_wait=1m", "60")]
    [InlineData("cleanup_wait=-1", "0")]
    public void CleanupWaitIsSentInSecondsAndNegativeMeansUntilTheAbortEnds(string pair, string expected)
    {
        Assert.Equal(expected, Options($"account=myacc;{pair}")["cleanup_wait"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("", "120")]
    [InlineData("abort_request_timeout=3", "3")]
    [InlineData("abort_request_timeout=2500ms", "3")]
    [InlineData("abort_request_timeout=0", "0")]
    [InlineData("abort_request_timeout=-1", "120")]
    public void AbortRequestTimeoutIsSentInSecondsAndNegativeIsTheOldBound(string pair, string expected)
    {
        Assert.Equal(expected, Options($"account=myacc;{pair}")["abort_request_timeout"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RetryTimeoutSetThroughBuilderLogsDeprecationWarningOnce()
    {
        var handler = new DsnHandler(_logger);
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
        var handler = new DsnHandler(_logger);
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

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyQuotedHostIsNotSent()
    {
        var options = Options("account=myacc;host=\"\"");

        Assert.False(options.ContainsKey("host"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=myacc.us-east-1", "myacc.us-east-1", null)]
    [InlineData("account=myacc.us-east-1;host=", "myacc.us-east-1", null)]
    [InlineData("host= ;account=my_acc.eu-west-1.aws", "my_acc.eu-west-1.aws", null)]
    [InlineData("host=h.snowflake.com;account=myacc.us-east-1", "myacc.us-east-1", "h.snowflake.com")]
    [InlineData("account=myacc.us-east-1;host=h.snowflake.com", "myacc.us-east-1", "h.snowflake.com")]
    public void AccountWithRegionIsSentWhole(string connectionString, string account, string? host)
    {
        var options = Options(connectionString);

        Assert.Equal(account, options["account"]);
        if (host is null)
            Assert.False(options.ContainsKey("host"));
        else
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
    [InlineData("1", "1")]
    [InlineData("on", "on")]
    public void BooleanAllowUnderscoresInHostIsTrimmedAndSent(string value, string expected)
    {
        var options = Options($"account=myacc;allowUnderscoresInHost={value}");

        Assert.Equal(expected, options["preserve_underscores_in_hostname"]);
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("2")]
    public void InvalidAllowUnderscoresInHostIsDroppedWithWarning(string value)
    {
        var options = Options($"account=myacc;allowUnderscoresInHost={value}");

        Assert.False(options.ContainsKey("preserve_underscores_in_hostname"));
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("validate_default_parameters", "yes")]
    [InlineData("validate_default_parameters", "2")]
    [InlineData("client_store_temporary_credential", "maybe")]
    [InlineData("client_store_temporary_credential", "-1")]
    public void InvalidBooleanWithDefaultIsReplacedByDefaultWithWarning(string key, string value)
    {
        var expected = Options("account=myacc")[key];

        var options = Options($"account=myacc;{key}={value}");

        Assert.Equal(expected, options[key]);
        AssertLogged(InvalidBooleanParameterIgnoredEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("2")]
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

        Assert.Equal(scheme, options["protocol"]);
        AssertLogged(InsecureSchemeEventId, warnings);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("protocol=http", 1)]
    [InlineData("protocol=https", 0)]
    [InlineData("ssl=false", 1)]
    [InlineData("ssl=true", 0)]
    [InlineData("protocol=http;ssl=true", 0)]
    [InlineData("protocol=https;ssl=false", 1)]
    [InlineData("protocol=http;ssl=maybe", 1)]
    public void PlainHttpLogsWarningForProtocolSfCoreUses(string pairs, int warnings)
    {
        Options($"account=myacc;{pairs}");

        AssertLogged(InsecureSchemeEventId, warnings);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("all", "ALL")]
    [InlineData("none", "NONE")]
    [InlineData("default", "DEFAULT")]
    [InlineData("ALL", "ALL")]
    [InlineData("Default", "DEFAULT")]
    public void SecondaryRolesAreUpperCased(string value, string expected)
    {
        Assert.Equal(expected, Options($"account=myacc;secondary_roles={value}")["secondary_roles"]);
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
    [InlineData("oauthEnableSingleUseRefreshTokens= true", "oauth_enable_single_use_refresh_tokens", "true")]
    public void CallerValuesReplaceDefaults(string pair, string key, string expected)
    {
        Assert.Equal(expected, Options($"account=myacc;{pair}")[key]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PrivateKeyIsSentWhenPrivateKeyFileIsEmpty()
    {
        var options = Options("account=myacc;private_key=KEY;private_key_file=\"\"");

        Assert.Equal("KEY", options["private_key"]);
        AssertLogged(PrivateKeyIgnoredForFileEventId, 0);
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
    [InlineData("off", 1)]
    [InlineData("0", 1)]
    [InlineData("true", 0)]
    public void DisableConsoleLoginIsNotSentAndFalseLogsWarning(string value, int warnings)
    {
        var options = Options($"account=myacc;disable_console_login={value}");

        Assert.False(options.ContainsKey("disable_console_login"));
        AssertLogged(ConsoleLoginNotSupportedEventId, warnings);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("certRevocationCheckMode=ADVISORY", "crl_check_mode", "ADVISORY")]
    [InlineData("enableCrlDiskCaching=false", "crl_enable_disk_caching", "false")]
    [InlineData("enableCrlInMemoryCaching=false", "crl_enable_memory_caching", "false")]
    [InlineData("allowCertificatesWithoutCrlUrl=true", "crl_allow_certificates_without_crl_url", "true")]
    [InlineData("crlDownloadTimeout=30", "crl_http_timeout", "30")]
    [InlineData("crlDownloadMaxSize=3000000000", "crl_max_download_size", "3000000000")]
    [InlineData("minTls=tls13", "min_tls_version", "tls13")]
    [InlineData("maxTls=tls12", "max_tls_version", "tls12")]
    public void CrlAndTlsKeysAreSentUnderTheOldNames(string pair, string key, string expected)
    {
        var options = Options($"account=myacc;{pair}");

        Assert.Equal(expected, options[key]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsetCrlKeysGetOldDriverDefaults()
    {
        var options = Options("account=myacc");

        Assert.Equal("true", options["crl_enable_disk_caching"]);
        Assert.Equal("true", options["crl_enable_memory_caching"]);
        Assert.Equal("false", options["crl_allow_certificates_without_crl_url"]);
        Assert.Equal("10", options["crl_http_timeout"]);
        Assert.Equal("20971520", options["crl_max_download_size"]);
        Assert.DoesNotContain(options.Keys, key => key.Equals("crl_check_mode", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("enabled", "ENABLED")]
    [InlineData("Advisory", "ADVISORY")]
    [InlineData("disabled", "DISABLED")]
    [InlineData(" ENABLED ", "ENABLED")]
    public void CertRevocationCheckModeIsSentInUpperCase(string value, string expected)
    {
        var options = Options($"account=myacc;certRevocationCheckMode={value}");

        Assert.Equal(expected, options["crl_check_mode"]);
        AssertLogged(CertRevocationNativeUsesEnabledEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("NATIVE")]
    [InlineData("native")]
    public void NativeCertRevocationCheckModeIsSentAsEnabledWithWarning(string value)
    {
        var options = Options($"account=myacc;certRevocationCheckMode={value}");

        Assert.Equal("ENABLED", options["crl_check_mode"]);
        AssertLogged(CertRevocationNativeUsesEnabledEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("certRevocationCheckMode=strict")]
    [InlineData("enableCrlDiskCaching=maybe")]
    [InlineData("enableCrlInMemoryCaching=maybe")]
    [InlineData("allowCertificatesWithoutCrlUrl=maybe")]
    [InlineData("crlDownloadTimeout=0")]
    [InlineData("crlDownloadTimeout=-5")]
    [InlineData("crlDownloadTimeout=soon")]
    [InlineData("crlDownloadMaxSize=0")]
    [InlineData("crlDownloadMaxSize=-1")]
    [InlineData("crlDownloadMaxSize=big")]
    public void InvalidCrlValueFailsWithInvalidConnectionString(string pair)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Options($"account=myacc;{pair}"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ServicePointConnectionLimitIsNotSent()
    {
        var options = Options("account=myacc;service_point_connection_limit=50");

        Assert.DoesNotContain(options.Keys, key => key.Equals("service_point_connection_limit", StringComparison.OrdinalIgnoreCase));
    }

    private Dictionary<string, string> Options(string connectionString)
    {
        var handler = new DsnHandler(_logger);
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
