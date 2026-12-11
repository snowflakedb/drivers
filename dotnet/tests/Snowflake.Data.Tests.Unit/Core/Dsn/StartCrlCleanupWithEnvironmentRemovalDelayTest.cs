using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class StartCrlCleanupWithEnvironmentRemovalDelayTest
{
    private const string ParamName = "CRL_CACHE_START_CLEANUP";
    private const string RemovalDelayName = "CRL_ON_DISK_CACHE_REMOVAL_DELAY";

    private readonly IEnvironmentFacade _environment = Substitute.For<IEnvironmentFacade>();
    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly DsnParamStore _store;
    private readonly StartCrlCleanupWithEnvironmentRemovalDelay _handler;

    public StartCrlCleanupWithEnvironmentRemovalDelayTest()
    {
        _store = new DsnParamStore(_logger);
        _environment.GetNullableInt(Arg.Any<EnvVar<int?>>()).Returns((int?)null);
        _handler = new StartCrlCleanupWithEnvironmentRemovalDelay(
            new EnvironmentDaysInSeconds(EnvVars.CrlCacheRemovalDelay, 36_500, _environment),
            RemovalDelayName);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, null)]
    [InlineData(-1, null)]
    [InlineData(0, true)]
    [InlineData(7, true)]
    [InlineData(36_500, true)]
    [InlineData(36_501, null)]
    public void StartsCleanupOnlyWhenEnvironmentSuppliesDelayWithinRange(int? environmentDays, bool? expected)
    {
        _environment.GetNullableInt(EnvVars.CrlCacheRemovalDelay).Returns(environmentDays);

        Assert.Equal(expected, Read(null));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void ValueThatIsPresentIsLeftUnchanged(bool read)
    {
        _environment.GetNullableInt(EnvVars.CrlCacheRemovalDelay).Returns(7);

        Assert.Equal(read, Read(read));
        _environment.DidNotReceiveWithAnyArgs().GetNullableInt(default);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("120")]
    [InlineData("0")]
    public void ConnectionStringRemovalDelayMeansTheEnvironmentIsNotTheSource(string written)
    {
        _environment.GetNullableInt(EnvVars.CrlCacheRemovalDelay).Returns(7);
        _store.SetValue("crl_on_disk_cache_removal_delay", written);

        Assert.Null(Read(null));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("")]
    [InlineData("  ")]
    public void BlankConnectionStringRemovalDelayCountsAsUnset(string written)
    {
        _environment.GetNullableInt(EnvVars.CrlCacheRemovalDelay).Returns(7);
        _store.SetValue("crl_on_disk_cache_removal_delay", written);

        Assert.True(Read(null));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RowStartsCleanupWithTheRemovalDelayVariable()
    {
        var row = DsnParamsRegistry.CrlCacheStartCleanup;

        Assert.Equal(ParamName, row.Name);
        Assert.Equal(DsnParamForwarding.Forwarded, row.Forwarding);
        Assert.Null(row.Default);
        Assert.Empty(row.Validators);
        var handler = Assert.IsType<StartCrlCleanupWithEnvironmentRemovalDelay>(Assert.Single(row.ReadHandlers));
        Assert.Same(Assert.Single(DsnParamsRegistry.CrlOnDiskCacheRemovalDelay.ReadHandlers), handler.RemovalDelay);
        Assert.Same(row, DsnParamsRegistry.Instance.Single(param => param.Name == ParamName));
    }

    private bool? Read(bool? read) => _handler.OnRead(new DsnParamContext(ParamName, null, _logger), _store, read);
}
