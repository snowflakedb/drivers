using System.Numerics;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.ResultSet;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class ResultSetReaderFactoryTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CreateOpensAReaderOverTheBatchesWithTheGivenCount()
    {
        var source = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int64(42)));

        using var reader = ResultSetReaderFactory.Instance.Create(source, UnitBatches.Descriptor(UnitBatches.FixedColumn()), 1, ConversionOptions.Default);

        var snowflakeReader = Assert.IsType<SnowflakeDbDataReader>(reader);
        Assert.Equal("C1", snowflakeReader.GetName(0));
        Assert.Equal(1, snowflakeReader.RecordsAffected);
        Assert.True(snowflakeReader.Read());
        Assert.Equal(42L, snowflakeReader.GetValue(0));
        Assert.False(snowflakeReader.Read());
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void CreateAppliesTheNumberOverflowSettingToTheReader(bool numberOverflowAsString)
    {
        var source = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int128(BigInteger.Pow(10, 32) - 1)));

        using var reader = ResultSetReaderFactory.Instance.Create(source, UnitBatches.Descriptor(UnitBatches.FixedColumn()), 1, ConversionOptions.Default with { NumberOverflowAsString = numberOverflowAsString });

        Assert.True(reader.Read());
        if (numberOverflowAsString)
            Assert.Equal("99999999999999999999999999999999", Assert.IsType<string>(reader.GetValue(0)));
        else
            AssertOverflowFailure(Assert.Throws<SnowflakeDataConversionException>(() => reader.GetValue(0)));
        Assert.Equal("99999999999999999999999999999999", reader.GetString(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void CreateResultSetAppliesTheNumberOverflowSettingToTheResultSet(bool numberOverflowAsString)
    {
        var source = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int128(BigInteger.Pow(10, 32) - 1)));

        using var resultSet = ResultSetReaderFactory.Instance.CreateResultSet(source, UnitBatches.Descriptor(UnitBatches.FixedColumn()), 1, ConversionOptions.Default with { NumberOverflowAsString = numberOverflowAsString });

        Assert.True(resultSet.Read());
        if (numberOverflowAsString)
            Assert.Equal("99999999999999999999999999999999", Assert.IsType<string>(resultSet.GetValue(0)));
        else
            Assert.IsType<OverflowException>(Assert.Throws<SnowflakeDriverException>(() => resultSet.GetValue(0)).InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CreateReadsDatesInTheGivenDateOutputFormat()
    {
        var source = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Dates(19_724)));

        using var reader = ResultSetReaderFactory.Instance.Create(source, UnitBatches.Descriptor(UnitBatches.DateColumn()), 1, ConversionOptions.Default with { DateOutputFormat = "DD-MON-YYYY" });

        Assert.True(reader.Read());
        Assert.Equal("02-Jan-2024", reader.GetString(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReaderFromCreateDisposesTheBatchesWhenClosed()
    {
        var source = new FakeRecordBatchSource();
        var reader = ResultSetReaderFactory.Instance.Create(source, UnitBatches.Descriptor(UnitBatches.FixedColumn()), -1, ConversionOptions.Default);
        Assert.Equal(0, source.DisposeCalls);

        reader.Close();

        Assert.Equal(1, source.DisposeCalls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CreateForSchemaOnlyReportsTheColumnsAndNoRows()
    {
        using var reader = ResultSetReaderFactory.Instance.CreateForSchemaOnly(UnitBatches.Descriptor(UnitBatches.FixedColumn(), UnitBatches.TextColumn("C2")));

        var snowflakeReader = Assert.IsType<SnowflakeDbDataReader>(reader);
        Assert.Equal(2, snowflakeReader.FieldCount);
        Assert.Equal("C2", snowflakeReader.GetName(1));
        Assert.Equal(typeof(long), snowflakeReader.GetFieldType(0));
        Assert.Equal(-1, snowflakeReader.RecordsAffected);
        Assert.False(snowflakeReader.HasRows);
        Assert.False(snowflakeReader.Read());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CreateResultSetOpensAResultSetOverTheBatchesWithTheGivenCount()
    {
        var source = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int64(42)));

        using var resultSet = ResultSetReaderFactory.Instance.CreateResultSet(source, UnitBatches.Descriptor(UnitBatches.FixedColumn()), 3, ConversionOptions.Default);

        Assert.Equal(3, resultSet.RecordsAffected);
        Assert.True(resultSet.Read());
        Assert.Equal(42L, resultSet.GetValue(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CreateMultiResultSetOpensEachStatementOnNextResultAsync()
    {
        var factory = ResultSetReaderFactory.Instance;
        var firstSource = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int64(1)));
        var secondSource = new FakeRecordBatchSource(UnitBatches.Batch(UnitBatches.Int64(2)));
        var multiResultSet = factory.CreateMultiResultSet("parent", ["child-1", "child-2"],
            (queryId, _) => Task.FromResult(factory.CreateResultSet(
                queryId == "child-1" ? firstSource : secondSource,
                UnitBatches.Descriptor(UnitBatches.FixedColumn()),
                -1,
                ConversionOptions.Default)));
        Assert.True(await multiResultSet.NextResultAsync(CancellationToken.None).ConfigureAwait(false));
        using var reader = factory.Create(multiResultSet);

        var snowflakeReader = Assert.IsType<SnowflakeDbDataReader>(reader);
        Assert.True(snowflakeReader.Read());
        Assert.Equal(1L, snowflakeReader.GetValue(0));
        Assert.False(snowflakeReader.Read());
        Assert.True(await snowflakeReader.NextResultAsync(CancellationToken.None).ConfigureAwait(false));
        Assert.True(snowflakeReader.Read());
        Assert.Equal(2L, snowflakeReader.GetValue(0));
        Assert.False(await snowflakeReader.NextResultAsync(CancellationToken.None).ConfigureAwait(false));
        Assert.False(snowflakeReader.IsClosed);
    }

    private static void AssertOverflowFailure(SnowflakeDataConversionException error)
    {
        Assert.Equal(270003, error.ErrorCode);
        Assert.Null(error.SqlState);
        Assert.IsType<OverflowException>(error.InnerException);
        Assert.Equal(
            $"Error: Failed to convert data [value hidden] from type FIXED to type Object. SqlState: , VendorCode: 270003, QueryId: {error.QueryId}",
            error.Message);
    }
}
