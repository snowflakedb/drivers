using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnParamsRegistryTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableVisitsAndEnumeratesParamsInOrderGiven()
    {
        var first = Timeout(TimeSpan.Zero) with { Name = "FIRST" };
        var second = NoDefaultText() with { Name = "SECOND" };
        var table = new DsnParamsRegistry([first, second]);
        var visitor = new RecordingVisitor();

        table.Accept(visitor);

        Assert.Equal(["FIRST", "SECOND"], visitor.Names);
        Assert.Equal<DsnParam>([first, second], table);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsTwoParamsOfSameNameIgnoringCase()
    {
        Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([Timeout(TimeSpan.Zero), Timeout(TimeSpan.Zero) with { Name = "mytimeout" }]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TryGetFindsParamIgnoringCase()
    {
        var table = new DsnParamsRegistry([Timeout(TimeSpan.Zero)]);

        Assert.True(table.TryGet("MyTimeout", out var param));
        Assert.Equal("MYTIMEOUT", param.Name);
        Assert.False(table.TryGet("other", out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsAliasThatIsNameOfAnotherParamIgnoringCase()
    {
        Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([Timeout(TimeSpan.Zero), NoDefaultText() with { Aliases = ["mytimeout"] }]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TryGetFindsParamByAliasIgnoringCase()
    {
        var table = new DsnParamsRegistry([Timeout(TimeSpan.Zero) with { Aliases = ["my_timeout"] }]);

        Assert.True(table.TryGet("My_Timeout", out var param));
        Assert.Equal("MYTIMEOUT", param.Name);
    }

    private static DsnParam<string> NoDefaultText() =>
        new(
            Name: "MYTEXT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: null,
            Aliases: []);

    private static DsnParam<TimeSpan> Timeout(TimeSpan defaultValue) =>
        new(
            Name: "MYTIMEOUT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: defaultValue,
            Aliases: []);

    private sealed class RecordingVisitor : IDsnParamVisitor
    {
        public List<string> Names { get; } = [];

        public void Visit<T>(DsnParam<T> param) => Names.Add(param.Name);
    }
}
