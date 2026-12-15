using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class EnvironmentSecondsTest
{
    private const string ParamName = "CHUNK_DOWNLOAD_READ_TIMEOUT";

    private readonly IEnvironmentFacade _environment = Substitute.For<IEnvironmentFacade>();
    private readonly ILogger _logger = NullLogger.Instance;
    private readonly DsnParamStore _store;

    public EnvironmentSecondsTest()
    {
        _environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
        _store = new DsnParamStore(_logger, new DsnParamsRegistry([DsnParamsRegistry.Account, Param()]));
        _store.SetValue("account", "a");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(45, "45")]
    [InlineData(0, "0")]
    [InlineData(-1, "-1")]
    public void EnvironmentSecondsAreSentUnchanged(int seconds, string expected)
    {
        _environment.GetNullableInt(EnvVars.ChunkDownloadIdleTimeout).Returns(seconds);

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = expected }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnsetEnvironmentVariableIsNotSent()
    {
        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionStringValueTakesPrecedenceOverEnvironment()
    {
        _environment.GetNullableInt(EnvVars.ChunkDownloadIdleTimeout).Returns(10);
        _store.SetValue("chunk_download_read_timeout", "120");

        var options = Handler().ToCoreOptions(_store);

        Assert.Equal(new Dictionary<string, string> { ["account"] = "a", [ParamName.ToLowerInvariant()] = "120" }, StringValues(options));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EnvironmentIsNotReadWhenConnectionStringSetsParameter()
    {
        _store.SetValue("chunk_download_read_timeout", "120");

        Handler().ToCoreOptions(_store);

        _environment.DidNotReceiveWithAnyArgs().GetNullableInt(default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RowReadsItsOwnEnvironmentVariable()
    {
        var row = DsnParamsRegistry.ChunkDownloadReadTimeout;

        Assert.Equal(ParamName, row.Name);
        Assert.Equal(DsnParamForwarding.Forwarded, row.Forwarding);
        Assert.Null(row.Default);
        var handler = Assert.IsType<EnvironmentSeconds>(Assert.Single(row.ReadHandlers));
        Assert.Equal("SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT", handler.EnvVar.Name);
    }

    private DsnHandler Handler() => new(_logger);

    private DsnParam<long?> Param() => new(
        Name: ParamName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new EnvironmentSeconds(EnvVars.ChunkDownloadIdleTimeout, _environment)],
        Validators: [],
        Default: null,
        Aliases: [])
    { Core = TestCoreParams.Named<long?>(ParamName) };

    private static Dictionary<string, string> StringValues(MapField<string, ConfigSetting> options) =>
        options.ToDictionary(option => option.Key, option => option.Value.StringValue);
}
