using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnParamStoreTest
{
    private static readonly TimeSpan Raised = TimeSpan.FromSeconds(300);

    private readonly IDsnParamReadHandler<TimeSpan> _handler = Substitute.For<IDsnParamReadHandler<TimeSpan>>();
    private readonly DsnParamStore _store = new(NullLogger.Instance);
    private readonly DsnParam<TimeSpan> _param;

    public DsnParamStoreTest()
    {
        _handler.OnRead(default!, default!, default).ReturnsForAnyArgs(Raised);
        _param = new(
            Name: "MYTIMEOUT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [_handler],
            Validators: [],
            Default: TimeSpan.FromSeconds(42),
            Aliases: [])
        { Core = TestCoreParams.Named<TimeSpan>("MYTIMEOUT") };
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RepeatedReadOfReadOnlyStoreRunsReadHandlersOnce()
    {
        _store.SetValue(_param.Name, "7");
        var frozen = _store.Freeze();

        var first = frozen.Read(_param);
        var second = frozen.Read(_param);

        Assert.Equal(Raised, first);
        Assert.Equal(Raised, second);
        _handler.ReceivedWithAnyArgs(1).OnRead(default!, default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RepeatedReadOfWritableStoreRunsReadHandlersEachTime()
    {
        _store.SetValue(_param.Name, "7");

        _store.Read(_param);
        _store.Read(_param);

        _handler.ReceivedWithAnyArgs(2).OnRead(default!, default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RepeatedReadOfUnparsedValueReportsSameFailureEachTime()
    {
        _store.SetValue(_param.Name, "1h");
        var frozen = _store.Freeze();
        var firstFailures = new List<SnowflakeDriverException>();
        var secondFailures = new List<SnowflakeDriverException>();

        Assert.False(frozen.TryReadValue(_param, out _, firstFailures));
        Assert.False(frozen.TryReadValue(_param, out _, secondFailures));

        var failure = Assert.Single(firstFailures);
        Assert.Equal("Invalid value of parameter MYTIMEOUT.", Assert.Single(failure.Args));
        Assert.Same(failure, Assert.Single(secondFailures));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FreezeMakesSameStoreReadOnlyAndKeepsFirstRead()
    {
        var param = new DsnParam<string>(
            Name: "MYTEXT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: null,
            Aliases: [])
        { Core = TestCoreParams.Named<string>("MYTEXT") };
        _store.SetValue(param.Name, "7");

        var frozen = _store.Freeze();

        Assert.Same(_store, frozen);
        Assert.Equal("7", frozen.Read(param));
        Assert.Throws<SnowflakeDriverException>(() => _store.SetValue(param.Name, "8"));
        Assert.Equal("7", frozen.Read(param));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadOnlyStoreRejectsWrites()
    {
        _store.SetValue("account", "a");
        var frozen = (IDsnParamStore)_store.Freeze();

        var set = Assert.Throws<SnowflakeDriverException>(() => frozen.SetValue("account", "b"));
        var remove = Assert.Throws<SnowflakeDriverException>(() => frozen.RemoveKey("account"));

        Assert.Equal(SFError.INTERNAL_ERROR, set.Error);
        Assert.Equal(SFError.INTERNAL_ERROR, remove.Error);
        Assert.True(frozen.TryGetValue("ACCOUNT", out var value));
        Assert.Equal("a", value);
    }
}
