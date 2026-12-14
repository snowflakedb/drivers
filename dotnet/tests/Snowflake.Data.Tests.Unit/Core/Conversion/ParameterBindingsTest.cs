using System.Data;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using Snowflake.Data.Core.Errors;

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

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MultiStatementCountParameterIsNotABinding()
    {
        Add("1", DbType.Int32, 42);
        Add("MULTI_STATEMENT_COUNT", DbType.Int16, (short)2);

        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.Equal(["1"], bindings.ByName.Keys);
        Assert.Equal(2L, bindings.MultiStatementCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MultiStatementCountAloneMeansNoBindings()
    {
        Add("MULTI_STATEMENT_COUNT", DbType.Int32, 2);

        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.True(bindings.IsEmpty);
        Assert.Equal(2L, bindings.MultiStatementCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParameterNamedLikeTheCountInAnotherCaseIsStillABinding()
    {
        Add("multi_statement_count", DbType.Int32, 2);

        var bindings = ParameterBindings.Resolve(_parameters);

        Assert.Contains("multi_statement_count", bindings.ByName.Keys);
        Assert.Null(bindings.MultiStatementCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoMultiStatementCountParameterReadsAsNull()
    {
        Add("1", DbType.Int32, 42);

        Assert.Null(ParameterBindings.Resolve(_parameters).MultiStatementCount);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(DbType.SByte, (sbyte)1, 1L)]
    [InlineData(DbType.Byte, (byte)2, 2L)]
    [InlineData(DbType.Int16, (short)3, 3L)]
    [InlineData(DbType.UInt16, (ushort)4, 4L)]
    [InlineData(DbType.Int32, 0, 0L)]
    [InlineData(DbType.UInt32, 5U, 5L)]
    [InlineData(DbType.Int64, 6L, 6L)]
    [InlineData(DbType.UInt64, 7UL, 7L)]
    [InlineData(DbType.String, "8", 8L)]
    public void MultiStatementCountIsReadAsAnInteger(DbType dbType, object value, long expected)
    {
        Add("MULTI_STATEMENT_COUNT", dbType, value);

        Assert.Equal(expected, ParameterBindings.Resolve(_parameters).MultiStatementCount);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LaterMultiStatementCountParameterWins()
    {
        Add("MULTI_STATEMENT_COUNT", DbType.Int32, 1);
        Add("MULTI_STATEMENT_COUNT", DbType.Int32, 2);

        Assert.Equal(2L, ParameterBindings.Resolve(_parameters).MultiStatementCount);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("two")]
    [InlineData("2.5")]
    [InlineData("-1")]
    [InlineData("99999999999999999999")]
    [InlineData((sbyte)-1)]
    [InlineData((short)-1)]
    [InlineData(-1)]
    [InlineData(-1L)]
    [InlineData(2.5)]
    [InlineData(3.7f)]
    [InlineData(true)]
    [InlineData(false)]
    [InlineData(ulong.MaxValue)]
    public void InvalidMultiStatementCountFailsTheConversion(object? value)
    {
        Add("MULTI_STATEMENT_COUNT", DbType.Object, value);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InvalidMultiStatementCountErrorMasksTheRawValue()
    {
        const string SensitiveValue = "secret-count-value";
        Add("MULTI_STATEMENT_COUNT", DbType.String, SensitiveValue);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));
        var publicMessage = exception.ToPublicException().Message;

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
        Assert.DoesNotContain(SensitiveValue, publicMessage);
        Assert.Contains("[value hidden]", publicMessage);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DecimalMultiStatementCountFailsTheConversion()
    {
        Add("MULTI_STATEMENT_COUNT", DbType.Decimal, 2.5m);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DbNullMultiStatementCountFailsTheConversion()
    {
        Add("MULTI_STATEMENT_COUNT", DbType.Int32, DBNull.Value);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
    }

    private void Add(string name, DbType dbType, object? value) =>
        _parameters.Add(new SnowflakeDbParameter { ParameterName = name, DbType = dbType, Value = value });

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
