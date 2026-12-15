using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class EnvironmentDaysInSecondsTest
{
    private const string ParamName = "CRL_VALIDITY_TIME";
    private const int NegativeEnvironmentVariableIgnoredEventId = 3005;
    private const int EnvironmentVariableAboveMaximumIgnoredEventId = 3006;
    private const int MaxDays = 36_500;

    private readonly IEnvironmentFacade _environment = Substitute.For<IEnvironmentFacade>();
    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly DsnParamStore _store;

    public EnvironmentDaysInSecondsTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        _store = new DsnParamStore(_logger);
        _environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
        _store.SetValue("account", "a");
    }

    public static TheoryData<int, string> DaysInSeconds => new()
    {
        { 0, "0" },
        { 1, "86400" },
        { 7, "604800" },
        { 36_500, "3153600000" },
    };

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(DaysInSeconds))]
    public void EnvironmentDaysAreSentInSeconds(int days, string expectedSeconds)
    {
        SetEnvironmentDays(days);

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = expectedSeconds }, StringValues(options));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("crl_validity_time")]
    [InlineData("CRL_VALIDITY_TIME")]
    public void ConnectionStringValueTakesPrecedenceOverEnvironment(string connectionStringKey)
    {
        SetEnvironmentDays(10);
        _store.SetValue(connectionStringKey, "120");

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = "120" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EnvironmentIsNotReadWhenConnectionStringSetsParameter()
    {
        _store.SetValue("crl_validity_time", "120");

        CoreOptions(_store);

        _environment.DidNotReceiveWithAnyArgs().GetNullableInt(default);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(-1)]
    [InlineData(int.MinValue)]
    public void NegativeEnvironmentValueIsNotSentAndIsLogged(int days)
    {
        SetEnvironmentDays(days);

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, StringValues(options));
        var warning = Assert.Single(LogCalls(NegativeEnvironmentVariableIgnoredEventId));
        var arguments = warning.GetArguments();
        Assert.Equal(LogLevel.Warning, arguments[0]);
        Assert.Equal("Environment variable SF_CRL_VALIDITY_TIME is negative and is ignored", arguments[2]!.ToString());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(36_501)]
    [InlineData(int.MaxValue)]
    public void EnvironmentValueAboveMaximumIsNotSentAndIsLogged(int days)
    {
        SetEnvironmentDays(days);

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, StringValues(options));
        var warning = Assert.Single(LogCalls(EnvironmentVariableAboveMaximumIgnoredEventId));
        var arguments = warning.GetArguments();
        Assert.Equal(LogLevel.Warning, arguments[0]);
        Assert.Equal("Environment variable SF_CRL_VALIDITY_TIME is above the maximum of 36500 and is ignored", arguments[2]!.ToString());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsetEnvironmentVariableIsNotSent()
    {
        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionStringValueIsKeptWhenEnvironmentVariableIsUnset()
    {
        _store.SetValue("crl_validity_time", "120");

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = "120" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringValueIsReplacedByEnvironmentValue()
    {
        SetEnvironmentDays(1);
        _store.SetValue("crl_validity_time", string.Empty);

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = "86400" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringValueIsDroppedWhenEnvironmentVariableIsUnset()
    {
        _store.SetValue("crl_validity_time", string.Empty);

        var options = CoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EnvironmentValueDoesNotMakeEmptyStoreNonEmpty()
    {
        SetEnvironmentDays(10);
        var empty = new DsnParamStore(NullLogger.Instance);

        CoreOptions(empty);

        Assert.Empty(empty.Keys);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("abc")]
    [InlineData("1.5")]
    [InlineData("  ")]
    [InlineData("9223372036854775808")]
    public void NonIntegerConnectionStringValueIsRejected(string written)
    {
        _store.SetValue("crl_validity_time", written);

        var exception = Assert.Throws<SnowflakeDriverException>(() => CoreOptions(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        _environment.DidNotReceiveWithAnyArgs().GetNullableInt(default);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("crl_validity_time")]
    [InlineData("CRL_ON_DISK_CACHE_REMOVAL_DELAY")]
    public void NegativeConnectionStringValueOfCrlRowIsRejected(string key)
    {
        SetEnvironmentDays(10);
        _store.SetValue(key, "-5");

        var exception = Assert.Throws<SnowflakeDriverException>(() => ProductionCoreOptions(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal($"Invalid value of parameter {key.ToUpperInvariant()}.", Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("crl_validity_time")]
    [InlineData("CRL_ON_DISK_CACHE_REMOVAL_DELAY")]
    public void ConnectionStringValueOfCrlRowAboveMaximumIsRejected(string key)
    {
        _store.SetValue(key, "3153600001");

        var exception = Assert.Throws<SnowflakeDriverException>(() => ProductionCoreOptions(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal($"Invalid value of parameter {key.ToUpperInvariant()}.", Assert.Single(exception.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("crl_validity_time", "crl_validity_time", "0")]
    [InlineData("crl_on_disk_cache_removal_delay", "crl_on_disk_cache_removal_delay", "0")]
    [InlineData("crl_validity_time", "crl_validity_time", "3153600000")]
    [InlineData("crl_on_disk_cache_removal_delay", "crl_on_disk_cache_removal_delay", "3153600000")]
    public void ConnectionStringValueOfCrlRowWithinRangeIsSent(string key, string sentKey, string written)
    {
        _store.SetValue(key, written);

        var options = StringValues(ProductionCoreOptions(_store));

        Assert.Equal(written, options[sentKey]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NegativeEnvironmentValueOfCrlRowIsNotSentAndDoesNotFail()
    {
        SetEnvironmentDays(-5);

        var options = StringValues(ProductionCoreOptions(_store));

        Assert.False(options.ContainsKey(ParamName));
        Assert.Single(LogCalls(NegativeEnvironmentVariableIgnoredEventId));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CrlValidityTimeRowReadsItsOwnEnvironmentVariable()
    {
        AssertRow(DsnParamsRegistry.CrlValidityTime, "CRL_VALIDITY_TIME", "SF_CRL_VALIDITY_TIME");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CrlOnDiskCacheRemovalDelayRowReadsItsOwnEnvironmentVariable()
    {
        AssertRow(DsnParamsRegistry.CrlOnDiskCacheRemovalDelay, "CRL_ON_DISK_CACHE_REMOVAL_DELAY", "SF_CRL_CACHE_REMOVAL_DELAY");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InstanceHoldsCrlRows()
    {
        Assert.Same(DsnParamsRegistry.CrlValidityTime, DsnParamsRegistry.Instance.Single(row => row.Name == "CRL_VALIDITY_TIME"));
        Assert.Same(DsnParamsRegistry.CrlOnDiskCacheRemovalDelay, DsnParamsRegistry.Instance.Single(row => row.Name == "CRL_ON_DISK_CACHE_REMOVAL_DELAY"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, null, null)]
    [InlineData(null, 120L, 120L)]
    [InlineData(5, null, 432000L)]
    [InlineData(5, 120L, 120L)]
    [InlineData(-1, null, null)]
    [InlineData(36_501, null, null)]
    [InlineData(36_501, 120L, 120L)]
    public void OnReadReplacesOnlyMissingValue(int? environmentDays, long? read, long? expected)
    {
        _environment.GetNullableInt(EnvVars.CrlValidityTime).Returns(environmentDays);
        var handler = new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, MaxDays, _environment);

        var result = handler.OnRead(new DsnParamContext(ParamName, null, _logger), _store, read);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0)]
    [InlineData(36_500)]
    public void OnReadDoesNotLogForDaysWithinRange(int days)
    {
        _environment.GetNullableInt(EnvVars.CrlValidityTime).Returns(days);
        var handler = new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, MaxDays, _environment);

        var result = handler.OnRead(new DsnParamContext(ParamName, null, _logger), _store, null);

        Assert.Equal(days * 86_400L, result);
        Assert.Empty(LogCalls(NegativeEnvironmentVariableIgnoredEventId));
        Assert.Empty(LogCalls(EnvironmentVariableAboveMaximumIgnoredEventId));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, false)]
    [InlineData(-1, false)]
    [InlineData(0, true)]
    [InlineData(36_500, true)]
    [InlineData(36_501, false)]
    public void SuppliesValueOnlyForDaysWithinRange(int? days, bool expected)
    {
        _environment.GetNullableInt(EnvVars.CrlValidityTime).Returns(days);
        var handler = new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, MaxDays, _environment);

        Assert.Equal(expected, handler.SuppliesValue());
        Assert.DoesNotContain(_logger.ReceivedCalls(), call => call.GetMethodInfo().Name == nameof(ILogger.Log));
    }

    private MapField<string, ConfigSetting> CoreOptions(DsnParamStore store) =>
        CoreOptions(store, new DsnParamsRegistry([DsnParamsRegistry.Account, Param()]));

    private MapField<string, ConfigSetting> ProductionCoreOptions(DsnParamStore store) =>
        CoreOptions(store, ProductionDsnRegistry.WithEnvironment(_environment));

    private MapField<string, ConfigSetting> CoreOptions(DsnParamStore store, DsnParamsRegistry registry)
    {
        var withRegistry = new DsnParamStore(store.Logger, registry);
        foreach (var key in store.Keys)
            withRegistry.SetValue(key, store.TryGetValue(key, out var value) ? value : string.Empty);

        return new DsnHandler(_logger).ToCoreOptions(withRegistry);
    }

    private DsnParam<long?> Param() => new(
        Name: ParamName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, MaxDays, _environment)],
        Validators: [],
        Default: null,
        Aliases: [])
    { Core = TestCoreParams.Named<long?>(ParamName) };

    private static void AssertRow(DsnParam<long?> row, string expectedName, string expectedEnvironmentVariableName)
    {
        Assert.Equal(expectedName, row.Name);
        Assert.Equal(DsnParamForwarding.Forwarded, row.Forwarding);
        Assert.Null(row.Default);
        Assert.IsType<Range<long>>(Assert.Single(row.Validators));
        var handler = Assert.IsType<EnvironmentDaysInSeconds>(Assert.Single(row.ReadHandlers));
        Assert.Equal(expectedEnvironmentVariableName, handler.EnvVar.Name);
        Assert.Equal(36_500, handler.MaxDays);
        Assert.Null(handler.EnvVar.DefaultValue);
    }

    private IEnumerable<NSubstitute.Core.ICall> LogCalls(int eventId) =>
        _logger.ReceivedCalls().Where(call =>
            call.GetMethodInfo().Name == nameof(ILogger.Log) && ((EventId)call.GetArguments()[1]!).Id == eventId);

    private void SetEnvironmentDays(int days) => _environment.GetNullableInt(EnvVars.CrlValidityTime).Returns(days);

    private static Dictionary<string, string> StringValues(MapField<string, ConfigSetting> options) =>
        options.ToDictionary(option => option.Key, option => option.Value.StringValue);
}
