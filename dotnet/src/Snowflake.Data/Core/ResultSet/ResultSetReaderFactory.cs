using System.Data.Common;
using Snowflake.Data.Client;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.ResultSet;

/// <summary>
/// Creates <see cref="SnowflakeDbDataReader"/> instances over a <see cref="SnowflakeResultSet"/> that converts values
/// through <see cref="ColumnConverterFactory"/>.
/// </summary>
internal sealed class ResultSetReaderFactory : IResultSetReaderFactory
{
    /// <summary>The shared stateless instance.</summary>
    internal static IResultSetReaderFactory Instance { get; } = new ResultSetReaderFactory();

    public DbDataReader Create(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, ConversionOptions options) =>
        Create(ResultSet(batches, descriptor, recordsAffected, options));

    public DbDataReader Create(ISnowflakeResultSet resultSet) =>
        new SnowflakeDbDataReader(resultSet, LoggerProvider.GetLogger<SnowflakeDbDataReader>());

    public ISnowflakeResultSet CreateResultSet(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, ConversionOptions options) =>
        ResultSet(batches, descriptor, recordsAffected, options);

    public ISnowflakeResultSet CreateMultiResultSet(
        string parentQueryId,
        IReadOnlyList<string> queryIds,
        Func<string, CancellationToken, Task<ISnowflakeResultSet>> openChild) =>
        new SnowflakeMultiStatementResultSet(
            parentQueryId,
            queryIds,
            openChild,
            LoggerProvider.GetLogger<SnowflakeMultiStatementResultSet>());

    public DbDataReader CreateForSchemaOnly(ResultSetDescriptor descriptor) =>
        Create(ResultSet(EmptyRecordBatchSource.Instance, descriptor, recordsAffected: -1, ConversionOptions.Resolve(descriptor, numberOverflowAsString: false)));

    private static SnowflakeResultSet ResultSet(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, ConversionOptions options) =>
        new(ResultSetInterpreter.Create, batches, ColumnConverterFactory.Instance, options,
            descriptor, recordsAffected, LoggerProvider.GetLogger<SnowflakeResultSet>());
}
