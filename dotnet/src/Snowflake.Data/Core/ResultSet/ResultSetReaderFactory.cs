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

    public DbDataReader Create(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, TimeZoneInfo sessionTimeZone) =>
        Create(ResultSet(batches, descriptor, recordsAffected, sessionTimeZone));

    public DbDataReader Create(ISnowflakeResultSet resultSet) =>
        new SnowflakeDbDataReader(resultSet, LoggerProvider.GetLogger<SnowflakeDbDataReader>());

    public ISnowflakeResultSet CreateResultSet(
        IRecordBatchSource batches,
        ResultSetDescriptor descriptor,
        int recordsAffected,
        TimeZoneInfo sessionTimeZone) =>
        ResultSet(batches, descriptor, recordsAffected, sessionTimeZone);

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
        Create(ResultSet(EmptyRecordBatchSource.Instance, descriptor, recordsAffected: -1, TimeZoneInfo.Local));

    private static SnowflakeResultSet ResultSet(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, TimeZoneInfo sessionTimeZone) =>
        new(ResultSetInterpreter.Instance, batches, ColumnConverterFactory.Instance,
            ConversionOptions.Resolve(descriptor) with { SessionTimeZone = sessionTimeZone },
            descriptor, recordsAffected, LoggerProvider.GetLogger<SnowflakeResultSet>());
}
