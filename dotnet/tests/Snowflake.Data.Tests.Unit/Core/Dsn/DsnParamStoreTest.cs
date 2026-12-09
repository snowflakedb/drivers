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
            Default: TimeSpan.FromSeconds(42));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RepeatedReadOfReadOnlyStoreRunsReadHandlersOnce()
    {
        _store.SetValue(_param.Name, "7");
        var memento = _store.GetMemento();

        var first = memento.Read(_param);
        var second = memento.Read(_param);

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
        var memento = _store.GetMemento();
        var firstFailures = new List<SnowflakeDriverException>();
        var secondFailures = new List<SnowflakeDriverException>();

        Assert.False(memento.TryReadValue(_param, out _, firstFailures));
        Assert.False(memento.TryReadValue(_param, out _, secondFailures));

        var failure = Assert.Single(firstFailures);
        Assert.Equal("Invalid value of parameter MYTIMEOUT.", Assert.Single(failure.Args));
        Assert.Same(failure, Assert.Single(secondFailures));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MementoTakenAfterWriteReadsNewValue()
    {
        var param = new DsnParam<string>(
            Name: "MYTEXT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: null);
        _store.SetValue(param.Name, "7");
        var first = _store.GetMemento();
        Assert.Equal("7", first.Read(param));

        _store.SetValue(param.Name, "8");
        var second = _store.GetMemento();

        Assert.Equal("8", second.Read(param));
        Assert.Equal("7", first.Read(param));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadOnlyStoreRejectsWrites()
    {
        _store.SetValue("account", "a");
        var memento = (IDsnParamStore)_store.GetMemento();

        var set = Assert.Throws<SnowflakeDriverException>(() => memento.SetValue("account", "b"));
        var remove = Assert.Throws<SnowflakeDriverException>(() => memento.RemoveKey("account"));

        Assert.Equal(SFError.INTERNAL_ERROR, set.Error);
        Assert.Equal(SFError.INTERNAL_ERROR, remove.Error);
        Assert.True(memento.TryGetValue("ACCOUNT", out var value));
        Assert.Equal("a", value);
    }
}
