using System.Diagnostics.CodeAnalysis;
using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnHandlerTest
{
    private const int UnsupportedParameterIgnoredEventId = 2001;
    private const int TransposedParameterNotSentEventId = 2006;
    private const int WrapperOnlyParameterNotSentEventId = 2007;
    private const int EmptyParameterUsesDefaultEventId = 2008;
    private const int RepeatedParameterUsesLastValueEventId = 2014;
    private const int NonProxyHostEntryNotSupportedEventId = 2024;
    private const int UnknownParameterNotSentEventId = 2025;
    private const int NonProxyHostEntryNotAHostEventId = 2026;

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly IEnvironmentFacade _environment = Substitute.For<IEnvironmentFacade>();
    private DsnParamStore _store = new(NullLogger.Instance);

    public DsnHandlerTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        _environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeysWithoutEntryAreNotForwardedAndLogWarningWithoutValue()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("mycustomkey", "Some Value");

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
        var message = Assert.Single(LoggedMessages(UnknownParameterNotSentEventId));
        Assert.Contains("mycustomkey", message);
        Assert.DoesNotContain("Some Value", message);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("password", "password")]
    [InlineData("token", "token")]
    [InlineData("port", "port")]
    [InlineData("query_tag", "query_tag")]
    [InlineData("timezone", "timezone")]
    [InlineData("client_session_keep_alive", "CLIENT_SESSION_KEEP_ALIVE")]
    [InlineData("client_session_keep_alive_heartbeat_frequency", "CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY")]
    [InlineData("client_prefetch_threads", "CLIENT_PREFETCH_THREADS")]
    [InlineData("log_query_text", "log_query_text")]
    [InlineData("log_query_parameters", "log_query_parameters")]
    [InlineData("log_max_query_length", "log_max_query_length")]
    [InlineData("oauthClientId", "oauth_client_id")]
    [InlineData("oauth_client_id", "oauth_client_id")]
    [InlineData("oauthClientSecret", "oauth_client_secret")]
    [InlineData("oauth_client_secret", "oauth_client_secret")]
    [InlineData("oauth_scope", "oauth_scope")]
    [InlineData("oauth_authorization_url", "oauth_authorization_url")]
    [InlineData("oauth_token_request_url", "oauth_token_request_url")]
    [InlineData("oauth_redirect_uri", "oauth_redirect_uri")]
    [InlineData("workload_identity_entra_resource", "workload_identity_entra_resource")]
    [InlineData("workload_impersonation_path", "workload_identity_impersonation_path")]
    [InlineData("workload_identity_impersonation_path", "workload_identity_impersonation_path")]
    [InlineData("wif_host", "wif_host")]
    [InlineData("private_key_password", "private_key_password")]
    [InlineData("preserve_underscores_in_hostname", "preserve_underscores_in_hostname")]
    public void DriverKeysAndCoreNamesAreForwardedUnderCanonicalName(string key, string forwardedKey)
    {
        var options = DefaultTableOptions($"account=myacc;{key}=1");

        Assert.Equal("1", options[forwardedKey]);
        AssertLogged(LogLevel.Warning, UnknownParameterNotSentEventId, times: 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PasscodeIsForwardedUnderDriverName()
    {
        var options = DefaultTableOptions("account=myacc;authenticator=username_password_mfa;passcode=1");

        Assert.Equal("1", options["passcode"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeyWrittenUnderAliasRunsHandlersOfItsParameter()
    {
        Handler(DsnParamsRegistry.Instance).Load("database=\"a;b\"", _store);

        Assert.Equal("\"a;b\"", _store.TryGetValue("DB", out var value) ? value : throw new KeyNotFoundException("DB"));
        Assert.Equal(["DB"], _store.Keys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParameterSetUnderTwoOfItsNamesFailsAndWritesNothing()
    {
        var handler = Handler(DsnParamsRegistry.Instance);

        var exception = Assert.Throws<SnowflakeDriverException>(() => handler.Load("account=myacc;PROXYHOST=a.snowflake.com;proxy_host=b.snowflake.com", _store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("Parameters proxyhost and proxy_host both set parameter PROXYHOST.", Assert.Single(exception.Args));
        Assert.Empty(_store.Keys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SchemeAndProtocolAreNamesOfOneParameter()
    {
        var handler = Handler(DsnParamsRegistry.Instance);

        var exception = Assert.Throws<SnowflakeDriverException>(() => handler.Load("account=myacc;SCHEME=https;PROTOCOL=https", _store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("Parameters scheme and protocol both set parameter SCHEME.", Assert.Single(exception.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeyWrittenUnderCoreNameIsStoredUnderDriverNameAndSentUnderCoreName()
    {
        var options = DefaultTableOptions("account=myacc;database=mydb");

        Assert.True(_store.TryGetValue("DB", out var stored));
        Assert.Equal("mydb", stored);
        Assert.Equal("mydb", options["database"]);
        Assert.False(options.ContainsKey("db"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("PRIVATE_KEY_PWD", "private_key_password")]
    [InlineData("OAUTHCLIENTID", "oauth_client_id")]
    [InlineData("OAUTHCLIENTSECRET", "oauth_client_secret")]
    public void SecretsWithCoreAliasAreForwarded(string key, string forwardedKey)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(key, "s3cret");

        var options = StringValues(Handler(DsnParamsRegistry.Instance).ToCoreOptions(_store));

        Assert.Equal("s3cret", options[forwardedKey]);
        Assert.Equal("myacc", options["account"]);
        AssertLogged(LogLevel.Warning, UnsupportedParameterIgnoredEventId, times: 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("proxyHost")]
    [InlineData("PROXYPORT")]
    [InlineData("ProxyUser")]
    [InlineData("proxyPassword")]
    [InlineData("NONPROXYHOSTS")]
    [InlineData("NO_PROXY")]
    [InlineData("USE_PROXY_ENV")]
    [InlineData("proxy_host")]
    [InlineData("proxy_port")]
    [InlineData("proxy_user")]
    [InlineData("proxy_password")]
    [InlineData("proxy")]
    [InlineData("proxy_scheme")]
    [InlineData("allow_empty_proxy")]
    public void ProxyKeysAreNotForwardedWhenUseProxyIsAbsent(string key)
    {
        var options = DefaultTableOptions($"account=myacc;{key}=true");

        Assert.Equal(DefaultTableOptionsWith(), options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("false")]
    [InlineData("off")]
    [InlineData("0")]
    public void ProxyKeysAreNotForwardedWhenUseProxyIsFalse(string useProxy)
    {
        var options = DefaultTableOptions(
            $"account=myacc;USEPROXY={useProxy};PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;PROXYUSER=u;PROXYPASSWORD=s3cret;"
            + "NONPROXYHOSTS=a.snowflake.com;NO_PROXY=b.snowflake.com;USE_PROXY_ENV=true");

        Assert.Equal(DefaultTableOptionsWith(), options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("true")]
    [InlineData("TRUE")]
    [InlineData("1")]
    [InlineData("on")]
    public void ProxyKeysAreForwardedWhenUseProxyIsTrue(string useProxy)
    {
        var options = DefaultTableOptions(
            $"account=myacc;USEPROXY={useProxy};PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;PROXYUSER=u;PROXYPASSWORD=s3cret;NONPROXYHOSTS=*.snowflake.com");

        Assert.Equal(
            DefaultTableOptionsWith(
                ("proxy_host", "proxy.snowflake.com"),
                ("proxy_port", "8080"),
                ("proxy_user", "u"),
                ("proxy_password", "s3cret"),
                ("no_proxy", ".snowflake.com")),
            options);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ProxyKeysWrittenUnderDriverNamesAreForwardedUnderCoreNames()
    {
        var options = DefaultTableOptions(
            "account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;PROXYUSER=u;PROXYPASSWORD=s3cret;no_proxy=a.snowflake.com");

        Assert.Equal(
            DefaultTableOptionsWith(
                ("proxy_host", "proxy.snowflake.com"),
                ("proxy_port", "8080"),
                ("proxy_user", "u"),
                ("proxy_password", "s3cret"),
                ("no_proxy", "a.snowflake.com")),
            options);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UseProxyEnvReplacesProxyHostAndPort()
    {
        var options = DefaultTableOptions("account=myacc;USEPROXY=true;USE_PROXY_ENV=true");

        Assert.Equal(DefaultTableOptionsWith(("use_proxy_env", "true")), options);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyProxyKeysAreNotSetAndLogNoDefaultWarning()
    {
        var options = DefaultTableOptions("account=myacc;USEPROXY=true;USE_PROXY_ENV=true;PROXYHOST=' ';PROXYUSER=' '");

        Assert.Equal(DefaultTableOptionsWith(("use_proxy_env", "true")), options);
        AssertLogged(LogLevel.Warning, EmptyParameterUsesDefaultEventId, times: 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("a.com", "a.com")]
    [InlineData("a.com|b.com", "a.com,b.com")]
    [InlineData(" a.com | b.com ", "a.com,b.com")]
    [InlineData("a.com%7Cb.com", "a.com,b.com")]
    [InlineData("*", "*")]
    [InlineData("*.a.com", ".a.com")]
    [InlineData("https://a.com", "a.com")]
    [InlineData("http://*.a.com", ".a.com")]
    [InlineData("a.com||", "a.com")]
    [InlineData("[::1]|a.com", "[::1],a.com")]
    [InlineData("*a.com|b.com", "b.com")]
    [InlineData("a*.com|b.com", "b.com")]
    [InlineData("*.|b.com", "b.com")]
    [InlineData("a.com,b.com|c.com", "c.com")]
    [InlineData("a.com%2Cb.com|c.com", "c.com")]
    [InlineData("10.0.0.0/8|c.com", "c.com")]
    [InlineData("a+b.com|c.com", "c.com")]
    [InlineData("*.a.*.com", null)]
    public void NonProxyHostsAreTranslatedToNoProxy(string nonProxyHosts, string? expected)
    {
        Skip.OnOldDriver("BD#nonproxyhosts-host-and-suffix-only", "pins the new driver's behavior");
        var options = DefaultTableOptions($"account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;NONPROXYHOSTS={nonProxyHosts}");

        Assert.Equal(expected, options.TryGetValue("no_proxy", out var noProxy) ? noProxy : null);
        Assert.False(options.ContainsKey("nonproxyhosts"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoProxyTheCallerSetWinsOverNonProxyHosts()
    {
        var options = DefaultTableOptions("account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;NO_PROXY=x.com;NONPROXYHOSTS=a.com");

        Assert.Equal("x.com", options["no_proxy"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsupportedNonProxyHostsEntryLogsWarning()
    {
        DefaultTableOptions("account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;NONPROXYHOSTS=a*.com|b.com");

        var message = Assert.Single(LoggedMessages(NonProxyHostEntryNotSupportedEventId));
        Assert.Contains("NONPROXYHOSTS", message);
        Assert.Contains("a*.com", message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SupportedNonProxyHostsWildcardsLogNoWarning()
    {
        DefaultTableOptions("account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;NONPROXYHOSTS=*.a.com|*|b.com");

        AssertLogged(LogLevel.Warning, NonProxyHostEntryNotSupportedEventId, times: 0);
        AssertLogged(LogLevel.Warning, NonProxyHostEntryNotAHostEventId, times: 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NonProxyHostsEntryThatIsNotAHostLogsWarningWithoutTheEntry()
    {
        DefaultTableOptions("account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;NONPROXYHOSTS=a.com%0D%0Aforged|b.com");

        var message = Assert.Single(LoggedMessages(NonProxyHostEntryNotAHostEventId));
        Assert.Contains("NONPROXYHOSTS", message);
        Assert.DoesNotContain("forged", message);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("USEPROXY=true", "PROXYHOST")]
    [InlineData("USEPROXY=true;PROXYPORT=8080", "PROXYHOST")]
    [InlineData("USEPROXY=true;PROXYHOST=proxy.snowflake.com", "PROXYPORT")]
    [InlineData("USEPROXY=true;PROXYHOST=' ';PROXYPORT=8080", "PROXYHOST")]
    [InlineData("USEPROXY=true;USE_PROXY_ENV=false;PROXYPORT=8080", "PROXYHOST")]
    [InlineData("USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;PROXYUSER=u", "PROXYPASSWORD")]
    [InlineData("USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080;PROXYUSER=u;PROXYPASSWORD=' '", "PROXYPASSWORD")]
    [InlineData("USEPROXY=true;USE_PROXY_ENV=true;proxy_user=u", "PROXYPASSWORD")]
    public void UseProxyWithoutRequiredKeysFails(string proxySettings, string missing)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => DefaultTableOptions($"account=myacc;{proxySettings}"));

        Assert.Equal(SFError.MISSING_CONNECTION_PROPERTY, exception.Error);
        Assert.Equal(missing, Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("0")]
    [InlineData("-1")]
    [InlineData("65536")]
    [InlineData("abc")]
    public void UseProxyWithInvalidProxyPortFails(string port)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(
            () => DefaultTableOptions($"account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT={port}"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("Invalid value of parameter PROXYPORT.", Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1")]
    [InlineData("65535")]
    public void UseProxyWithProxyPortInRangeIsForwarded(string port)
    {
        var options = DefaultTableOptions($"account=myacc;USEPROXY=true;PROXYHOST=proxy.snowflake.com;PROXYPORT={port}");

        Assert.Equal(port, options["proxy_port"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InvalidUseProxyFails()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(
            () => DefaultTableOptions("account=myacc;USEPROXY=maybe;PROXYHOST=proxy.snowflake.com;PROXYPORT=8080"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("Invalid value of parameter USEPROXY.", Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("MAXPOOLSIZE", "5")]
    [InlineData("MinPoolSize", "5")]
    [InlineData("CHANGEDSESSION", "Destroy")]
    [InlineData("WAITINGFORIDLESESSIONTIMEOUT", "5")]
    [InlineData("EXPIRATIONTIMEOUT", "5")]
    [InlineData("poolingEnabled", "true")]
    [InlineData("CONNECTION_TIMEOUT", "5")]
    [InlineData("retry_timeout", "5")]
    public void PoolKeysAreNotForwarded(string key, string value)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(key, value);

        var options = StringValues(Handler(ProductionRegistry()).ToCoreOptions(_store));

        Assert.False(options.ContainsKey(key));
        Assert.Equal("myacc", options["account"]);
        AssertLogged(LogLevel.Debug, WrapperOnlyParameterNotSentEventId);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("DISABLE_SAML_URL_CHECK", " true", "true")]
    [InlineData("passcodeInPassword", "false ", "false")]
    [InlineData("INCLUDERETRYREASON", " true ", "true")]
    [InlineData("disableQueryContextCache", "\ttrue", "true")]
    [InlineData("GCS_USE_DOWNSCOPED_CREDENTIAL", "false\n", "false")]
    public void DefaultTableTrimsBooleanValues(string key, string value, string expected)
    {
        var handler = Handler(ProductionRegistry());
        _store.SetValue(key, value);

        handler.ApplyHandlers(key, _store);

        Assert.True(_store.TryGetValue(key, out var stored));
        Assert.Equal(expected, stored);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplyHandlersOfUnknownKeyDoesNothing()
    {
        _store.SetValue("mykey", " x ");

        Handler(ProductionRegistry()).ApplyHandlers("mykey", _store);

        Assert.Equal(" x ", _store.TryGetValue("mykey", out var value) ? value : throw new KeyNotFoundException("mykey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplyHandlersPassesParamAndNoRawValue()
    {
        var paramHandler = Substitute.For<IDsnParamWriteHandler>();
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [paramHandler], ReadHandlers: [], Validators: [], Default: null, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });

        handler.ApplyHandlers("mykey", _store);

        paramHandler.Received(1).OnWrite(
            Arg.Is<DsnParamContext>(context => context.ParamName == "MYKEY" && context.RawValue == null),
            _store);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadWritesEachKeyAndPassesRawValueToItsHandlers()
    {
        var paramHandler = Substitute.For<IDsnParamWriteHandler>();
        paramHandler.When(h => h.OnWrite(Arg.Any<DsnParamContext>(), _store))
            .Do(_ => Assert.Equal("\" raw \"", _store.TryGetValue("mykey", out var value) ? value : throw new KeyNotFoundException("mykey")));
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [paramHandler], ReadHandlers: [], Validators: [], Default: null, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });

        handler.Load("account=myacc;MYKEY='\" raw \"'", _store);

        Assert.Equal("myacc", _store.TryGetValue("account", out var value1) ? value1 : throw new KeyNotFoundException("account"));
        paramHandler.Received(1).OnWrite(
            Arg.Is<DsnParamContext>(context => context.RawValue == "'\" raw \"'"),
            _store);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadMapsMalformedConnectionStringToInvalidConnectionStringAndWritesNothing()
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => Handler().Load("account=myacc;user", _store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.IsType<ArgumentException>(exception.InnerException);
        Assert.Empty(_store.Keys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentLoadsSeeTheirOwnRawValues()
    {
        var seen = new System.Collections.Concurrent.ConcurrentBag<(string Stored, string? Raw)>();
        var recorder = Substitute.For<IDsnParamWriteHandler>();
        recorder.When(h => h.OnWrite(Arg.Any<DsnParamContext>(), Arg.Any<IDsnParamStore>()))
            .Do(call =>
            {
                call.Arg<IDsnParamStore>().TryGetValue("MYKEY", out var stored);
                seen.Add((stored!, call.Arg<DsnParamContext>().RawValue));
            });
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [recorder], ReadHandlers: [], Validators: [], Default: null, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });

        Parallel.For(0, 200, i => handler.Load($"MYKEY=v{i}", new DsnParamStore(NullLogger.Instance, _store.Registry)));

        Assert.Equal(200, seen.Count);
        Assert.All(seen, entry => Assert.Equal(entry.Stored, entry.Raw));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultsReachOptionsThroughHandlersButNotStore()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [TrimValue.Instance], ReadHandlers: [], Validators: [], Default: " 7 ", Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("account", "myacc");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal("7", options["mykey"].StringValue);
        Assert.False(_store.TryGetValue("MYKEY", out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyValueOfForwardedParamIsSentAsDefault()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("mykey", "");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["mykey"] = "7" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringGetsNoDefaultsSoConnectionsTomlIsNotOverridden()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });

        var options = handler.ToCoreOptions(_store);

        Assert.Empty(options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("maxPoolSize=5")]
    [InlineData("poolingEnabled=false;connection_timeout=10")]
    [InlineData("disable_console_login=true")]
    public void ConnectionStringWithoutCoreKeyGetsNoDefaultsSoConnectionsTomlIsNotOverridden(string connectionString)
    {
        var handler = Handler(DsnParamsRegistry.Instance);
        handler.Load(connectionString, _store);

        var options = handler.ToCoreOptions(_store);

        Assert.False(_store.HasConnectionDetails());
        Assert.Empty(options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=myacc")]
    [InlineData("maxPoolSize=5;mycustomkey=v")]
    [InlineData("proxyHost=proxy.snowflake.com")]
    public void ConnectionStringWithCoreKeyHasConnectionDetails(string connectionString)
    {
        var handler = Handler(DsnParamsRegistry.Instance);
        handler.Load(connectionString, _store);

        Assert.True(_store.HasConnectionDetails());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("poolingEnabled=true")]
    [InlineData("maxPoolSize=5;minPoolSize=1")]
    public void ConnectionStringWithOnlyWrapperOnlyKeysResolvesWithoutForwardedDefaults(string connectionString)
    {
        var handler = Handler(DsnParamsRegistry.Instance);
        handler.Load(connectionString, _store);

        var resolved = handler.Resolve(_store);

        Assert.Equal(_store.Keys.OrderBy(key => key), resolved.Keys.OrderBy(key => key));
        Assert.False(resolved.TryGetValue(DsnParamsRegistry.Application.Name, out _));
        Assert.False(resolved.TryGetValue(DsnParamsRegistry.LoginTimeout.Name, out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringPassesDefaultTable()
    {
        var options = Handler(DsnParamsRegistry.Instance).ToCoreOptions(_store);

        Assert.Empty(options);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultsOfParamsNotForwardedStayOutOfOptionsAndResolvedStore()
    {
        var validator = new RecordingValidator();
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7", Aliases: []));

        var options = handler.ToCoreOptions(_store);
        var resolved = handler.Resolve(_store);

        Assert.Empty(options);
        Assert.Empty(resolved.Keys);
        Assert.Equal(["7", "7"], validator.Reads);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TypedDefaultOfForwardedParamIsSentFormattedByItsParser()
    {
        var handler = Handler(new DsnParamsRegistry(
        [
            DsnParamsRegistry.Account,
            new DsnParam<TimeSpan>(
                Name: "MYTIMEOUT",
                Forwarding: DsnParamForwarding.Forwarded,
                WriteHandlers: [],
                ReadHandlers: [],
                Validators: [],
                Default: TimeSpan.FromSeconds(42),
                Aliases: []) { Core = TestCoreParams.Named<TimeSpan>("MYTIMEOUT") },
        ]));
        _store.SetValue("account", "myacc");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mytimeout"] = "42" }, StringValues(options));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("5")]
    public void ForwardedParamWithReadHandlersIsSentAsRead(string? raw)
    {
        var read = Substitute.For<IDsnParamReadHandler<TimeSpan>>();
        read.OnRead(default!, default!, default).ReturnsForAnyArgs(TimeSpan.FromSeconds(90));
        var handler = Handler(new DsnParamsRegistry(
        [
            DsnParamsRegistry.Account,
            new DsnParam<TimeSpan>(
                Name: "MYTIMEOUT",
                Forwarding: DsnParamForwarding.Forwarded,
                WriteHandlers: [],
                ReadHandlers: [read],
                Validators: [],
                Default: TimeSpan.FromSeconds(42),
                Aliases: []) { Core = TestCoreParams.Named<TimeSpan>("MYTIMEOUT") },
        ]));
        _store.SetValue("account", "myacc");
        if (raw is not null)
            _store.SetValue("mytimeout", raw);

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mytimeout"] = "90" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadHandlerOfForwardedParamSeesDefaultOfAnotherForwardedParam()
    {
        var reader = new DsnParam<string>(
            Name: "READER",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [new CopyRawValue("DEFAULTED")],
            Validators: [],
            Default: "absent",
            Aliases: [])
        { Core = TestCoreParams.Named<string>("READER") };
        var defaulted = new DsnParam<string>(
            Name: "DEFAULTED",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: "fallback",
            Aliases: [])
        { Core = TestCoreParams.Named<string>("DEFAULTED") };
        var handler = Handler(new DsnParamsRegistry([DsnParamsRegistry.Account, reader, defaulted]));
        _store.SetValue("account", "myacc");

        var resolved = handler.Resolve(_store);
        var options = handler.ToCoreOptions(_store);

        Assert.Equal("fallback", resolved.Read(reader));
        Assert.Equal(
            new Dictionary<string, string> { ["account"] = "myacc", ["reader"] = "fallback", ["defaulted"] = "fallback" },
            StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CallerValueWinsOverDefault()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("mykey", "3");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["mykey"] = "3" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransposedParameterIsReplacedByDerivedKey()
    {
        var handler = Handler(
            new DsnParam<string>(Name: "OLDKEY", Forwarding: DsnParamForwarding.Transposed, WriteHandlers: [new DeriveKey("new_key")], ReadHandlers: [], Validators: [], Default: null, Aliases: []),
            new DsnParam<string>(Name: "NEW_KEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: null, Aliases: []) { Core = TestCoreParams.Named<string>("NEW_KEY") });
        _store.SetValue("oldkey", "5");
        handler.ApplyHandlers("oldkey", _store);

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["new_key"] = "5" }, StringValues(options));
        Assert.Equal("5", _store.TryGetValue("oldkey", out var value) ? value : throw new KeyNotFoundException("oldkey"));
        AssertLogged(LogLevel.Debug, TransposedParameterNotSentEventId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsupportedParameterIsNotForwardedAndLogsWarning()
    {
        var handler = Handler(new DsnParam<string>(Name: "OLDKEY", Forwarding: DsnParamForwarding.Unsupported, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: null, Aliases: []));
        _store.SetValue("account", "myacc");
        _store.SetValue("oldkey", "5");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
        AssertLogged(LogLevel.Warning, UnsupportedParameterIgnoredEventId);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("7")]
    public void ForwardedParamWhoseReadHandlersReadEmptyValueIsNotSent(string? defaultValue)
    {
        var read = Substitute.For<IDsnParamReadHandler<string>>();
        read.OnRead(default!, default!, default!).ReturnsForAnyArgs(string.Empty);
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [read], Validators: [], Default: defaultValue, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("account", "myacc");
        _store.SetValue("mykey", "x");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyDefaultOfForwardedParamIsNotSent()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: string.Empty, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("account", "myacc");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ToCoreOptionsRejectsWithFirstValidatorFailure()
    {
        var first = new SnowflakeDriverException(SFError.INVALID_CONNECTION_PARAMETER_VALUE, null, "1bad", "APPLICATION");
        var second = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "other");
        var firstValidator = new RecordingValidator(first);
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [firstValidator, new RecordingValidator(second)], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") });
        _store.SetValue("account", "myacc");

        var exception = Record.Exception(() => handler.ToCoreOptions(_store));

        Assert.Same(first, exception);
        Assert.True(HasValue(Assert.Single(firstValidator.Stores), "MYKEY", "7"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResolveAddsForwardedDefaultsToCopyAndValidatesIt()
    {
        var validator = new RecordingValidator();
        var handler = Handler(new DsnParam<string>(Name: "WITHDEFAULT", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("WITHDEFAULT") });
        _store.SetValue("account", "myacc");

        var resolved = handler.Resolve(_store);

        Assert.True(HasValue(resolved, "WITHDEFAULT", "7"));
        Assert.True(HasValue(resolved, "account", "myacc"));
        Assert.False(_store.TryGetValue("WITHDEFAULT", out _));
        Assert.Same(resolved, Assert.Single(validator.Stores));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResolveReturnsAStoreItResolvedWithoutValidatingItAgain()
    {
        var validator = new RecordingValidator();
        var param = new DsnParam<string>(Name: "WITHDEFAULT", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7", Aliases: []) { Core = TestCoreParams.Named<string>("WITHDEFAULT") };
        var handler = Handler(param);
        var resolved = handler.Resolve(_store);

        var again = handler.Resolve(resolved);
        var byOtherHandler = Handler(param).Resolve(resolved);

        Assert.Same(resolved, again);
        Assert.NotSame(resolved, byOtherHandler);
        Assert.Equal(2, validator.Stores.Count);
        Assert.Same(resolved, validator.Stores[0]);
        Assert.Same(byOtherHandler, validator.Stores[1]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResolveRejectsWithFailureOfFirstParamInTable()
    {
        var first = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "first");
        var second = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "second");
        var handler = Handler(
            new DsnParam<string>(Name: "FIRST", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [new RecordingValidator(first)], Default: "1", Aliases: []),
            new DsnParam<string>(Name: "SECOND", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [new RecordingValidator(second)], Default: "2", Aliases: []));

        var exception = Record.Exception(() => handler.Resolve(_store));

        Assert.Same(first, exception);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlerValidatesOnlyWithItsOwnTable()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("maxPoolSize", "0");

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultHandlerRunsDefaultTableValidators()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("maxPoolSize", "0");

        var exception = Assert.Throws<SnowflakeDriverException>(() => Handler(ProductionRegistry()).ToCoreOptions(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal("Invalid value of parameter MAXPOOLSIZE.", Assert.Single(exception.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadKeepsLastValueOfRepeatedKeyAndLogsError()
    {
        Handler().Load("user=first;account=a;USER=second", _store);

        Assert.Equal("second", _store.TryGetValue("user", out var value) ? value : throw new KeyNotFoundException("user"));
        AssertLogged(LogLevel.Error, RepeatedParameterUsesLastValueEventId);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("role=PUBLIC;application=\"x;role=ACCOUNTADMIN;y=\"", "application", "x;role=ACCOUNTADMIN;y=")]
    [InlineData("role=PUBLIC;application='x\";role=ACCOUNTADMIN;y=\"'", "application", "x\";role=ACCOUNTADMIN;y=\"")]
    [InlineData("role=PUBLIC;db=\"x;role=ACCOUNTADMIN;y\"", "db", "\"x;role=ACCOUNTADMIN;y\"")]
    public void LoadIgnoresPairWrittenInsideQuotedValue(string connectionString, string quotedKey, string expectedValue)
    {
        Skip.OnOldDriver("BD#quoted-values-not-split", "pins the new driver's behavior");
        Handler(DsnParamsRegistry.Instance).Load(connectionString, _store);

        Assert.Equal("PUBLIC", _store.TryGetValue("role", out var value) ? value : throw new KeyNotFoundException("role"));
        Assert.Equal(expectedValue, _store.TryGetValue(quotedKey, out var value1) ? value1 : throw new KeyNotFoundException(quotedKey));
        AssertLogged(LogLevel.Error, RepeatedParameterUsesLastValueEventId, times: 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("db=\"a;b\"", "\"a;b\"")]
    [InlineData("db=\"a=b\"", "\"a=b\"")]
    [InlineData("db=\"My\"\"Db;x\"", "\"My\"Db;x\"")]
    public void LoadKeepsQuotesOfObjectNameContainingSeparator(string connectionString, string expectedValue)
    {
        Handler(ProductionRegistry()).Load(connectionString, _store);

        Assert.Equal(expectedValue, _store.TryGetValue("db", out var value) ? value : throw new KeyNotFoundException("db"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadKeepsParsedRoleWhenKeyWithEscapedEqualsSignHidesAnotherRole()
    {
        Handler(ProductionRegistry()).Load("role=PUBLIC;x===\"'a;role=ACCOUNTADMIN;b='\"", _store);

        Assert.Equal("PUBLIC", _store.TryGetValue("role", out var value) ? value : throw new KeyNotFoundException("role"));
        Assert.Equal("'a;role=ACCOUNTADMIN;b='", _store.TryGetValue("x=", out var hidden) ? hidden : throw new KeyNotFoundException("x="));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadDoesNotLogKeysThatOnlyAppearInsideValues()
    {
        Handler().Load("account=a;password=\"p;part=1;part=2\"", _store);

        Assert.Equal("p;part=1;part=2", _store.TryGetValue("password", out var value) ? value : throw new KeyNotFoundException("password"));
        AssertLogged(LogLevel.Error, RepeatedParameterUsesLastValueEventId, times: 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OAuthWithoutScopeRoleOrEndpointResolvesWithoutFailure()
    {
        Skip.OnOldDriver("BD#oauth-scope-or-role-not-required", "pins the new driver's behavior");
        var handler = Handler(DsnParamsRegistry.Instance);
        handler.Load("account=a;authenticator=oauth", _store);

        var options = handler.ToCoreOptions(_store);

        Assert.Equal("oauth", options["authenticator"].StringValue);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LoadReportsKeysBeforeHandlersRemoveThem()
    {
        var store = new DsnParamStore(_logger);

        Assert.False(Handler(DsnParamsRegistry.Instance).Load(string.Empty, store));
        Assert.True(Handler(DsnParamsRegistry.Instance).Load("host=", store));
        Assert.Empty(store.Keys);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParameterWithReadHandlersIsSentWithReadValueUnderItsName()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("mykey", "1");

        var options = Handler(ParamWithReadHandler(new Append("0"), fallback: null)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mykey"] = "10" }, StringValues(options));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("mykey")]
    [InlineData("MyKey")]
    [InlineData("MYKEY")]
    public void ForwardedParameterWithoutReadHandlersIsSentUnderItsName(string writtenKey)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(writtenKey, "x");
        var param = ParamWithReadHandler(new Append("0"), fallback: null) with { ReadHandlers = [] };

        var options = Handler(param).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mykey"] = "x" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParameterWithReadHandlersIsSentWhenOnlyItsDefaultApplies()
    {
        _store.SetValue("account", "myacc");

        var options = Handler(ParamWithReadHandler(new Append("0"), fallback: string.Empty)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mykey"] = "0" }, StringValues(options));
        AssertLogged(LogLevel.Warning, EmptyParameterUsesDefaultEventId, times: 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParameterWhoseReadValueIsEmptyIsNotSent()
    {
        _store.SetValue("account", "myacc");

        var options = Handler(ParamWithReadHandler(new Append(string.Empty), fallback: string.Empty)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WrittenValueIsNotSentWhenReadHandlerReturnsEmpty()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("mykey", "x");

        var options = Handler(ParamWithReadHandler(new Constant(string.Empty), fallback: null)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WrittenValueOfParameterWithReadHandlersIsNotSentWhenParameterIsNotForwarded()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("mykey", "x");
        var param = ParamWithReadHandler(new Append("0"), fallback: null) with { Forwarding = DsnParamForwarding.WrapperOnly };

        var options = Handler(param).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
        AssertLogged(LogLevel.Debug, WrapperOnlyParameterNotSentEventId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParameterWithoutDefaultWhoseReadHandlersReturnNullIsNotSent()
    {
        _store.SetValue("account", "myacc");

        var options = Handler(ParamWithReadHandler(new Constant(null), fallback: null)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParameterWithoutReadHandlersAndEmptyDefaultIsNotSentAndNotLogged()
    {
        _store.SetValue("account", "myacc");
        var param = ParamWithReadHandler(new Append("0"), fallback: string.Empty) with { ReadHandlers = [] };

        var options = Handler(param).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc" }, StringValues(options));
        AssertLogged(LogLevel.Warning, EmptyParameterUsesDefaultEventId, times: 0);
    }

    private static DsnParam<string> ParamWithReadHandler(IDsnParamReadHandler<string> handler, string? fallback) =>
        new(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [handler], Validators: [], Default: fallback, Aliases: []) { Core = TestCoreParams.Named<string>("MYKEY") };

    /// <summary>Creates a handler for a table of ACCOUNT and <paramref name="dsnParams"/>.</summary>
    private DsnHandler Handler(params DsnParam<string>[] dsnParams) => Handler(new DsnParamsRegistry([DsnParamsRegistry.Account, .. dsnParams]));

    /// <summary>Creates a handler, and moves the store to the table of <paramref name="dsnParamsRegistry"/> keeping its values.</summary>
    private DsnHandler Handler(DsnParamsRegistry dsnParamsRegistry)
    {
        var store = new DsnParamStore(_store.Logger, dsnParamsRegistry);
        foreach (var key in _store.Keys.ToList())
            store.SetValue(key, _store.TryGetValue(key, out var value) ? value : throw new KeyNotFoundException(key));

        _store = store;
        return new DsnHandler(_logger);
    }

    private DsnParamsRegistry ProductionRegistry() => ProductionDsnRegistry.WithEnvironment(_environment);

    /// <summary>Loads <paramref name="connectionString"/> into a store that logs to the test's logger, and returns the options of the default table.</summary>
    private Dictionary<string, string> DefaultTableOptions(string connectionString)
    {
        _store = new DsnParamStore(_logger);
        var handler = Handler(DsnParamsRegistry.Instance);
        handler.Load(connectionString, _store);
        return StringValues(handler.ToCoreOptions(_store));
    }

    private static Dictionary<string, string> StringValues(MapField<string, ConfigSetting> options) =>
        options.ToDictionary(option => option.Key, option => option.Value.StringValue);

    private static bool HasValue(IReadOnlyDsnParamStore store, string key, string expected) =>
        store.TryGetValue(key, out var value) && value == expected;

    /// <summary>The options the default table sends for <c>account=myacc</c>, with <paramref name="extra"/> added.</summary>
    private static Dictionary<string, string> DefaultTableOptionsWith(params (string Key, string Value)[] extra)
    {
        var handler = new DsnHandler(NullLogger.Instance);
        var store = new DsnParamStore(NullLogger.Instance);
        handler.Load("account=myacc", store);
        var options = StringValues(handler.ToCoreOptions(store));
        foreach (var (key, value) in extra)
            options[key] = value;

        return options;
    }

    private IEnumerable<string> LoggedMessages(int eventId) =>
        _logger.ReceivedCalls()
            .Select(call => call.GetArguments())
            .Where(arguments => arguments.Length == 5 && arguments[1] is EventId id && id.Id == eventId)
            .Select(arguments => arguments[2]?.ToString() ?? string.Empty);

    private void AssertLogged(LogLevel level, int eventId, int times = 1) =>
        _logger.Received(times).Log(
            level,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());

    private sealed class RecordingValidator : IDsnParamValidator<string>
    {
        private readonly SnowflakeDriverException? _failure;

        public RecordingValidator(SnowflakeDriverException? failure = null) => _failure = failure;

        public List<IReadOnlyDsnParamStore> Stores { get; } = [];

        public List<string> Reads { get; } = [];

        public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, string read, [NotNullWhen(false)] out SnowflakeDriverException? error)
        {
            Stores.Add(store);
            Reads.Add(read);
            error = _failure;
            return error is null;
        }

    }

    private sealed class CopyRawValue : IDsnParamReadHandler<string>
    {
        private readonly string _source;

        public CopyRawValue(string source) => _source = source;

        public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read) =>
            store.TryGetValue(_source, out var value) ? value : read;
    }

    private sealed class DeriveKey : IDsnParamWriteHandler
    {
        private readonly string _target;

        public DeriveKey(string target) => _target = target;

        public void OnWrite(DsnParamContext context, IDsnParamStore store)
        {
            if (store.TryGetValue(context.ParamName, out var value) && value is not null)
                store.SetValue(_target, value);
            else
                store.RemoveKey(_target);
        }
    }

    private sealed class Constant : IDsnParamReadHandler<string>
    {
        private readonly string? _value;

        internal Constant(string? value)
        {
            _value = value;
        }

        public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, [AllowNull] string read) => _value!;
    }

    private sealed class Append : IDsnParamReadHandler<string>
    {
        private readonly string _suffix;

        internal Append(string suffix)
        {
            _suffix = suffix;
        }

        public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, [AllowNull] string read) => read + _suffix;
    }
}
