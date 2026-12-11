using System.Data;
using Snowflake.Data.Client;
using Snowflake.Data.Core.DataConversion.ParameterConversion;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class ParameterBindingsTest
{
    private readonly SnowflakeDbParameterCollection _parameters = new();

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArraysNamedByPositionAreStagedInPositionOrder()
    {
        AddArray("2", "b1", "b2", "b3");
        AddArray("1", "a1", "a2", "a3");

        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.Equal(6, bindings.StageCellCount);
        Assert.Equal([["a1", "a2", "a3"], ["b1", "b2", "b3"]], bindings.StageColumns.Select(column => column.Texts.ToArray()));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoParametersCannotBeStaged()
    {
        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.Equal(0, bindings.StageCellCount);
        Assert.Empty(bindings.StageColumns);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScalarNextToAnArrayCannotBeStaged()
    {
        AddArray("1", "a1", "a2");
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "2", DbType = DbType.String, Value = "b" });

        AssertCannotBeStaged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArraysOfDifferentLengthsCannotBeStaged()
    {
        AddArray("1", "a1", "a2");
        AddArray("2", "b1");

        AssertCannotBeStaged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyArraysCannotBeStaged()
    {
        AddArray("1");
        AddArray("2");

        AssertCannotBeStaged();
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("a", "b")]
    [InlineData("1", "3")]
    [InlineData("0", "1")]
    [InlineData("01", "2")]
    [InlineData("+1", "2")]
    public void ArraysNotNamedOneToNCannotBeStaged(string firstName, string secondName)
    {
        AddArray(firstName, "a1", "a2");
        AddArray(secondName, "b1", "b2");

        AssertCannotBeStaged();
    }

    private void AddArray(string name, params string[] values) =>
        _parameters.Add(new SnowflakeDbParameter { ParameterName = name, DbType = DbType.String, Value = values });

    private void AssertCannotBeStaged()
    {
        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.Equal(0, bindings.StageCellCount);
        Assert.Empty(bindings.StageColumns);
        Assert.False(bindings.IsEmpty);
    }
}
