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

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ForwardedParamTakesNameAndAliasesFromItsCoreParam()
    {
        var core = new CoreParam("database", "DB", ["database"], CoreValueType.String);
        var table = new DsnParamsRegistry([DsnParam.Forward<string>(core)]);

        Assert.True(table.TryGet("Database", out var param));
        Assert.Equal("DB", param.Name);
        Assert.Same(core, param.Core);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsForwardedParamWithoutCoreParam()
    {
        var forwarded = NoDefaultText() with { Forwarding = DsnParamForwarding.Forwarded };

        var exception = Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([forwarded]));

        Assert.StartsWith("Parameter MYTEXT is forwarded but has no sf_core parameter.", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsParamNamedOtherThanItsCoreParam()
    {
        var renamed = DsnParam.Forward<string>(TestCoreParams.Named<string>("MYTEXT")) with { Name = "OTHER" };

        var exception = Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([renamed]));

        Assert.StartsWith("Parameter OTHER is not named MYTEXT or declares aliases of its own.", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsParamWithCoreParamAndAliasesOfItsOwn()
    {
        var aliased = DsnParam.Forward<string>(TestCoreParams.Named<string>("MYTEXT")) with { Aliases = ["my_text"] };

        var exception = Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([aliased]));

        Assert.StartsWith("Parameter MYTEXT is not named MYTEXT or declares aliases of its own.", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsParamReadingTypeItsCoreParamDoesNotAccept()
    {
        var core = new CoreParam("flag", "FLAG", [], CoreValueType.Bool);

        var exception = Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([DsnParam.Forward<int>(core)]));

        Assert.StartsWith("Parameter FLAG reads Int32, which sf_core's Bool parameter flag does not accept.", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TableRejectsTwoParamsSentAsSameCoreParam()
    {
        var core = TestCoreParams.Named<string>("MYTEXT");

        var exception = Assert.Throws<ArgumentException>(() => new DsnParamsRegistry([DsnParam.Forward<string>(core), DsnParam.Forward<string>(core)]));

        Assert.StartsWith("Two parameters are sent as sf_core parameter mytext.", exception.Message);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("String", typeof(string), true)]
    [InlineData("String", typeof(int), false)]
    [InlineData("Int", typeof(string), true)]
    [InlineData("Int", typeof(int), true)]
    [InlineData("Int", typeof(long), true)]
    [InlineData("Int", typeof(TimeSpan), true)]
    [InlineData("Int", typeof(bool), false)]
    [InlineData("Bool", typeof(bool), true)]
    [InlineData("Bool", typeof(int), false)]
    [InlineData("Double", typeof(double), true)]
    [InlineData("Double", typeof(int), false)]
    [InlineData("Bytes", typeof(string), true)]
    [InlineData("Bytes", typeof(int), false)]
    public void CoreParamAcceptsTextAndTypesHoldingItsValues(string valueType, Type type, bool accepted)
    {
        var core = new CoreParam("key", "KEY", [], (CoreValueType)Enum.Parse(typeof(CoreValueType), valueType));

        Assert.Equal(accepted, core.Accepts(type));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultTableSendsEveryForwardedParamAsCoreParam()
    {
        var violations = DsnParamsRegistry.Instance
            .Where(param => param.Forwarding == DsnParamForwarding.Forwarded && param.Core is null)
            .Select(param => param.Name);

        Assert.Empty(violations);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("SCHEME")]
    [InlineData("PROTOCOL")]
    public void DefaultTableFindsSchemeUnderBothNames(string name)
    {
        Assert.True(DsnParamsRegistry.Instance.TryGet(name, out var param));
        Assert.Same(DsnParamsRegistry.Scheme, param);
    }

    private static DsnParam<string> NoDefaultText() =>
        new(
            Name: "MYTEXT",
            Forwarding: DsnParamForwarding.WrapperOnly,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: [],
            Default: null,
            Aliases: []);

    private static DsnParam<TimeSpan> Timeout(TimeSpan defaultValue) =>
        new(
            Name: "MYTIMEOUT",
            Forwarding: DsnParamForwarding.WrapperOnly,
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
