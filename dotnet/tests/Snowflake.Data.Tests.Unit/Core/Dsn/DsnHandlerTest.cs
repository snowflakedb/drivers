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

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly IEnvironmentFacade _environment = Substitute.For<IEnvironmentFacade>();
    private DsnParamStore _store = new(NullLogger.Instance);

    public DsnHandlerTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        _environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeysWithoutWrapperHandlingAreForwardedUnchanged()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("mycustomkey", "Some Value");

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["mycustomkey"] = "Some Value" }, StringValues(options));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("PRIVATE_KEY_PWD")]
    [InlineData("OAUTHCLIENTID")]
    [InlineData("OAUTHCLIENTSECRET")]
    public void SecretsWithCoreAliasAreForwarded(string key)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(key, "s3cret");

        var options = StringValues(Handler(DsnParamsRegistry.Instance).ToCoreOptions(_store));

        Assert.Equal("s3cret", options[key]);
        Assert.Equal("myacc", options["ACCOUNT"]);
        AssertLogged(LogLevel.Warning, UnsupportedParameterIgnoredEventId, times: 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("PROXYPASSWORD")]
    [InlineData("proxyPassword")]
    public void SecretsWithoutCoreAliasAreNotForwarded(string key)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(key, "s3cret");

        var options = StringValues(Handler(ProductionRegistry()).ToCoreOptions(_store));

        Assert.False(options.ContainsKey(key));
        Assert.Equal("myacc", options["ACCOUNT"]);
        AssertLogged(LogLevel.Warning, UnsupportedParameterIgnoredEventId);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("USEPROXY")]
    [InlineData("proxyHost")]
    [InlineData("PROXYPORT")]
    [InlineData("ProxyUser")]
    [InlineData("NONPROXYHOSTS")]
    public void LegacyProxyKeysAreNotForwarded(string key)
    {
        _store.SetValue("account", "myacc");
        _store.SetValue(key, "proxy.snowflake.com");

        var options = StringValues(Handler(ProductionRegistry()).ToCoreOptions(_store));

        Assert.False(options.ContainsKey(key));
        Assert.Equal("myacc", options["ACCOUNT"]);
        AssertLogged(LogLevel.Warning, UnsupportedParameterIgnoredEventId);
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
        Assert.Equal("myacc", options["ACCOUNT"]);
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
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [paramHandler], ReadHandlers: [], Validators: [], Default: null));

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
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [paramHandler], ReadHandlers: [], Validators: [], Default: null));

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
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [recorder], ReadHandlers: [], Validators: [], Default: null));

        Parallel.For(0, 200, i => handler.Load($"MYKEY=v{i}", new DsnParamStore(NullLogger.Instance, _store.Registry)));

        Assert.Equal(200, seen.Count);
        Assert.All(seen, entry => Assert.Equal(entry.Stored, entry.Raw));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultsReachOptionsThroughHandlersButNotStore()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [TrimValue.Instance], ReadHandlers: [], Validators: [], Default: " 7 "));
        _store.SetValue("account", "myacc");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal("7", options["MYKEY"].StringValue);
        Assert.False(_store.TryGetValue("MYKEY", out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyValueOfForwardedParamIsSentAsDefault()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7"));
        _store.SetValue("mykey", "");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["MYKEY"] = "7" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringGetsNoDefaultsSoConnectionsTomlIsNotOverridden()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7"));

        var options = handler.ToCoreOptions(_store);

        Assert.Empty(options);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("maxPoolSize=5")]
    [InlineData("poolingEnabled=false;connection_timeout=10")]
    [InlineData("disable_console_login=true")]
    [InlineData("proxyHost=proxy.snowflake.com")]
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
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7"));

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
            new DsnParam<TimeSpan>(
                Name: "MYTIMEOUT",
                Forwarding: DsnParamForwarding.Forwarded,
                WriteHandlers: [],
                ReadHandlers: [],
                Validators: [],
                Default: TimeSpan.FromSeconds(42)),
        ]));
        _store.SetValue("account", "myacc");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["MYTIMEOUT"] = "42" }, StringValues(options));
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
            new DsnParam<TimeSpan>(
                Name: "MYTIMEOUT",
                Forwarding: DsnParamForwarding.Forwarded,
                WriteHandlers: [],
                ReadHandlers: [read],
                Validators: [],
                Default: TimeSpan.FromSeconds(42)),
        ]));
        _store.SetValue("account", "myacc");
        if (raw is not null)
            _store.SetValue("mytimeout", raw);

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["MYTIMEOUT"] = "90" }, StringValues(options));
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
            Default: "absent");
        var defaulted = new DsnParam<string>(
            Name: "DEFAULTED",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: "fallback");
        var handler = Handler(new DsnParamsRegistry([reader, defaulted]));
        _store.SetValue("account", "myacc");

        var resolved = handler.Resolve(_store);
        var options = handler.ToCoreOptions(_store);

        Assert.Equal("fallback", resolved.Read(reader));
        Assert.Equal(
            new Dictionary<string, string> { ["account"] = "myacc", ["READER"] = "fallback", ["DEFAULTED"] = "fallback" },
            StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CallerValueWinsOverDefault()
    {
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [], Default: "7"));
        _store.SetValue("mykey", "3");

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["MYKEY"] = "3" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransposedParameterIsReplacedByDerivedKey()
    {
        var handler = Handler(new DsnParam<string>(Name: "OLDKEY", Forwarding: DsnParamForwarding.Transposed, WriteHandlers: [new DeriveKey("new_key")], ReadHandlers: [], Validators: [], Default: null));
        _store.SetValue("oldkey", "5");
        handler.ApplyHandlers("oldkey", _store);

        var options = handler.ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["new_key"] = "5" }, StringValues(options));
        Assert.Equal("5", _store.TryGetValue("oldkey", out var value) ? value : throw new KeyNotFoundException("oldkey"));
        AssertLogged(LogLevel.Debug, TransposedParameterNotSentEventId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ToCoreOptionsRejectsWithFirstValidatorFailure()
    {
        var first = new SnowflakeDriverException(SFError.INVALID_CONNECTION_PARAMETER_VALUE, null, "1bad", "APPLICATION");
        var second = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "other");
        var firstValidator = new RecordingValidator(first);
        var handler = Handler(new DsnParam<string>(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [firstValidator, new RecordingValidator(second)], Default: "7"));
        _store.SetValue("account", "myacc");

        var exception = Record.Exception(() => handler.ToCoreOptions(_store));

        Assert.Same(first, exception);
        Assert.True(HasValue(Assert.Single(firstValidator.Stores), "MYKEY", "7"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResolveAddsForwardedDefaultsToCopyAndValidatesIt()
    {
        var validator = new RecordingValidator();
        var handler = Handler(new DsnParam<string>(Name: "WITHDEFAULT", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7"));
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
        var param = new DsnParam<string>(Name: "WITHDEFAULT", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [validator], Default: "7");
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
            new DsnParam<string>(Name: "FIRST", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [new RecordingValidator(first)], Default: "1"),
            new DsnParam<string>(Name: "SECOND", Forwarding: DsnParamForwarding.WrapperOnly, WriteHandlers: [], ReadHandlers: [], Validators: [new RecordingValidator(second)], Default: "2"));

        var exception = Record.Exception(() => handler.Resolve(_store));

        Assert.Same(first, exception);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlerValidatesOnlyWithItsOwnTable()
    {
        _store.SetValue("account", "myacc");
        _store.SetValue("maxPoolSize", "0");

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["maxPoolSize"] = "0" }, StringValues(options));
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
        Handler().Load("account=a;authenticator=oauth", _store);

        var options = Handler().ToCoreOptions(_store);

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

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["MYKEY"] = "10" }, StringValues(options));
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

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["MYKEY"] = "x" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParameterWithReadHandlersIsSentWhenOnlyItsDefaultApplies()
    {
        _store.SetValue("account", "myacc");

        var options = Handler(ParamWithReadHandler(new Append("0"), fallback: string.Empty)).ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "myacc", ["MYKEY"] = "0" }, StringValues(options));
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
        new(Name: "MYKEY", Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [handler], Validators: [], Default: fallback);

    private DsnHandler Handler(params DsnParam<string>[] dsnParams) => Handler(new DsnParamsRegistry(dsnParams));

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

    private static Dictionary<string, string> StringValues(MapField<string, ConfigSetting> options) =>
        options.ToDictionary(option => option.Key, option => option.Value.StringValue);

    private static bool HasValue(IReadOnlyDsnParamStore store, string key, string expected) =>
        store.TryGetValue(key, out var value) && value == expected;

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
