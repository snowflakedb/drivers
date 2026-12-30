using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class TelemetryParamsTest
{
    private readonly DsnHandler _handler = new(NullLogger.Instance);
    private readonly TelemetryFlushDefaults _defaults = new();
    private readonly DsnParamsRegistry _registry;

    public TelemetryParamsTest()
    {
        var environment = Substitute.For<IEnvironmentFacade>();
        environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
        _registry = ProductionDsnRegistry.WithTelemetryFlushDefaults(environment, _defaults);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FlushSettingsAreNotSentWhileNeitherTheConnectionStringNorTheFacadeSetsThem()
    {
        Assert.Empty(TelemetryOptions("account=a"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FlushSettingsReadOnlyTheFacadeDefaultAndNoEnvironmentVariable()
    {
        Assert.IsType<TelemetryDefaultValue>(Assert.Single(DsnParamsRegistry.TelemetryFlushSize.ReadHandlers));
        Assert.IsType<TelemetryDefaultValue>(Assert.Single(DsnParamsRegistry.TelemetryFlushIntervalMs.ReadHandlers));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FlushDefaultChangedAfterResolvingDoesNotChangeTheResolvedOptions()
    {
        _defaults.SetFlushSize(42);
        _defaults.SetFlushInterval(30_000);
        var store = new DsnParamStore(NullLogger.Instance, _registry);
        _handler.Load("account=a", store);
        var resolved = _handler.Resolve(store);

        _defaults.SetFlushSize(99);
        _defaults.SetFlushInterval(40_000);
        var options = _handler.ToCoreOptions(resolved);

        Assert.Equal("42", options["telemetry_flush_size"].StringValue);
        Assert.Equal("30000", options["telemetry_flush_interval_ms"].StringValue);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FacadeDefaultsAreSentWhenTheConnectionStringDoesNotSetThem()
    {
        _defaults.SetFlushSize(50);
        _defaults.SetFlushInterval(30_000);

        Assert.Equal(["telemetry_flush_interval_ms=30000", "telemetry_flush_size=50"], TelemetryOptions("account=a"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionStringTakesPrecedenceOverTheFacadePerSetting()
    {
        _defaults.SetFlushSize(50);
        _defaults.SetFlushInterval(30_000);

        Assert.Equal(["telemetry_flush_interval_ms=30000", "telemetry_flush_size=7"], TelemetryOptions("account=a;Telemetry_Flush_Size=7"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyConnectionStringValueUsesTheFacadeDefault()
    {
        _defaults.SetFlushSize(50);

        Assert.Equal(["telemetry_flush_size=50"], TelemetryOptions("account=a;telemetry_flush_size="));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("telemetry_flush_size=")]
    [InlineData("telemetry_flush_interval_ms=")]
    public void EmptyConnectionStringValueWithoutAFacadeDefaultIsNotSent(string setting)
    {
        Assert.Empty(TelemetryOptions($"account=a;{setting}"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("telemetry_flush_size=1", "telemetry_flush_size=1")]
    [InlineData("telemetry_flush_size=10000", "telemetry_flush_size=10000")]
    [InlineData("telemetry_flush_interval_ms=1000", "telemetry_flush_interval_ms=1000")]
    [InlineData("telemetry_flush_interval_ms=86400000", "telemetry_flush_interval_ms=86400000")]
    public void FlushSettingInsideTheRangeIsSent(string setting, string expected)
    {
        Assert.Equal([expected], TelemetryOptions($"account=a;{setting}"));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("telemetry_flush_size=0", "TELEMETRY_FLUSH_SIZE")]
    [InlineData("telemetry_flush_size=10001", "TELEMETRY_FLUSH_SIZE")]
    [InlineData("telemetry_flush_size=many", "TELEMETRY_FLUSH_SIZE")]
    [InlineData("telemetry_flush_interval_ms=999", "TELEMETRY_FLUSH_INTERVAL_MS")]
    [InlineData("telemetry_flush_interval_ms=86400001", "TELEMETRY_FLUSH_INTERVAL_MS")]
    public void FlushSettingOutsideTheRangeIsAnInvalidConnectionString(string setting, string paramName)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => CoreOptions($"account=a;{setting}"));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Equal([$"Invalid value of parameter {paramName}."], exception.Args);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a", null)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=", null)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=yes", null)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=true", true)]
    [InlineData("account=a;client_telemetry_enabled= False ", false)]
    [InlineData("account=a;CLIENT_OUT_OF_BAND_TELEMETRY_ENABLED=false", null)]
    public void ClientTelemetryEnabledHasNoValueUnlessTheConnectionStringSetsABoolean(string connectionString, bool? expected)
    {
        var store = Resolve(connectionString);

        var found = store.TryRead(DsnParamsRegistry.ClientTelemetryEnabled, out var read, []);

        Assert.Equal(expected is not null, found);
        Assert.Equal(expected, read);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClientTelemetryEnabledIsNotSentWhenTheConnectionStringDoesNotSetIt()
    {
        Assert.DoesNotContain(CoreOptions("account=a").Keys, key => key.Contains("telemetry", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=false", "false")]
    [InlineData("account=a;client_telemetry_enabled= True ", "true")]
    public void ClientTelemetryEnabledIsSentAsClientTelemetryOptin(string connectionString, string expected)
    {
        var options = CoreOptions(connectionString);

        Assert.Equal(expected, options["client_telemetry_optin"].StringValue);
        Assert.DoesNotContain(options.Keys, key => string.Equals(key, "CLIENT_TELEMETRY_ENABLED", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=")]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=yes")]
    public void ClientTelemetryEnabledWithoutABooleanSendsNoClientTelemetryOptin(string connectionString)
    {
        Assert.DoesNotContain(CoreOptions(connectionString).Keys, key => key.Contains("telemetry", StringComparison.OrdinalIgnoreCase));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=yes;client_telemetry_optin=false", "false")]
    [InlineData("account=a;client_telemetry_optin=false;CLIENT_TELEMETRY_ENABLED=yes", "false")]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=;client_telemetry_optin=false", "false")]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=yes;client_telemetry_optin=true", "true")]
    public void ClientTelemetryEnabledWithoutABooleanKeepsTheOptin(string connectionString, string expected)
    {
        Assert.Equal(expected, CoreOptions(connectionString)["client_telemetry_optin"].StringValue);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=false;client_telemetry_optin=true")]
    [InlineData("account=a;client_telemetry_optin=true;CLIENT_TELEMETRY_ENABLED=false")]
    public void ClientTelemetryEnabledFalseWinsOverAnOptinWrittenInEitherOrder(string connectionString)
    {
        Assert.Equal("false", CoreOptions(connectionString)["client_telemetry_optin"].StringValue);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;client_telemetry_optin=false;CLIENT_TELEMETRY_ENABLED=true")]
    [InlineData("account=a;CLIENT_TELEMETRY_ENABLED=true;client_telemetry_optin=false")]
    public void ClientTelemetryEnabledReplacesAnOptinWrittenInEitherOrder(string connectionString)
    {
        Assert.Equal("true", CoreOptions(connectionString)["client_telemetry_optin"].StringValue);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;client_telemetry_optin= false ", "false")]
    [InlineData("account=a;client_telemetry_optin=True", "true")]
    public void OptinWrittenDirectlyIsTrimmedAndSent(string connectionString, string expected)
    {
        Assert.Equal(expected, CoreOptions(connectionString)["client_telemetry_optin"].StringValue);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OptinWrittenDirectlyWithoutABooleanIsNotSent()
    {
        Assert.False(CoreOptions("account=a;client_telemetry_optin=yes").ContainsKey("client_telemetry_optin"));
    }

    private List<string> TelemetryOptions(string connectionString, DsnParamsRegistry? registry = null) =>
        CoreOptions(connectionString, registry)
            .Where(option => option.Key.StartsWith("telemetry", StringComparison.OrdinalIgnoreCase))
            .Select(option => $"{option.Key}={option.Value.StringValue}")
            .OrderBy(text => text, StringComparer.Ordinal)
            .ToList();

    private MapField<string, ConfigSetting> CoreOptions(string connectionString, DsnParamsRegistry? registry = null)
    {
        var store = new DsnParamStore(NullLogger.Instance, registry ?? _registry);
        _handler.Load(connectionString, store);
        return _handler.ToCoreOptions(store);
    }

    private IReadOnlyDsnParamStore Resolve(string connectionString)
    {
        var store = new DsnParamStore(NullLogger.Instance, _registry);
        _handler.Load(connectionString, store);
        return _handler.Resolve(store);
    }
}
