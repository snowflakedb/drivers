using System.Data.Common;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Interfaces;

/// <summary>
/// Creates the <see cref="DbDataReader"/> that the statement layer returns over an sf_core result.
/// </summary>
internal interface IResultSetReaderFactory
{
    /// <summary>
    /// Creates a reader over the rows of an executed query.
    /// </summary>
    /// <param name="batches">The result's batches; the reader takes ownership and disposes it when it is closed.</param>
    /// <param name="descriptor">The column metadata and rows-affected count of the result.</param>
    /// <param name="recordsAffected">The value the reader reports as <see cref="DbDataReader.RecordsAffected"/>.</param>
    /// <param name="sessionTimeZone">The time zone TIMESTAMP_LTZ values are read in.</param>
    /// <param name="numberOverflowAsString">Whether a FIXED value outside the range of its CLR type is read as its digits.</param>
    DbDataReader Create(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, TimeZoneInfo sessionTimeZone, bool numberOverflowAsString);

    /// <summary>
    /// Creates a reader over an existing <see cref="ISnowflakeResultSet"/>; the reader takes ownership and closes it on close.
    /// </summary>
    DbDataReader Create(ISnowflakeResultSet resultSet);

    /// <summary>
    /// Creates the result set over the rows of one executed statement; the caller owns it until it hands it on.
    /// </summary>
    /// <param name="batches">The result's batches; the result set takes ownership and disposes it when it is closed.</param>
    /// <param name="descriptor">The column metadata and rows-affected count of the result.</param>
    /// <param name="recordsAffected">The value the result set reports as <see cref="ISnowflakeResultSet.RecordsAffected"/>.</param>
    /// <param name="sessionTimeZone">The time zone TIMESTAMP_LTZ values are read in.</param>
    /// <param name="numberOverflowAsString">Whether a FIXED value outside the range of its CLR type is read as its digits.</param>
    ISnowflakeResultSet CreateResultSet(IRecordBatchSource batches, ResultSetDescriptor descriptor, int recordsAffected, TimeZoneInfo sessionTimeZone, bool numberOverflowAsString);

    /// <summary>
    /// Creates a multi-statement result set positioned before its first statement; call
    /// <see cref="ISnowflakeResultSet.NextResultAsync"/> to open the first statement.
    /// </summary>
    /// <param name="parentQueryId">The query ID of the multi-statement query itself.</param>
    /// <param name="queryIds">The query IDs of the child statements, in order.</param>
    /// <param name="openChild">Opens the result of the statement with the given query ID when the result set moves to it.</param>
    ISnowflakeResultSet CreateMultiResultSet(
        string parentQueryId,
        IReadOnlyList<string> queryIds,
        Func<string, CancellationToken, Task<ISnowflakeResultSet>> openChild);

    /// <summary>
    /// Creates a reader that reports the schema of a described query and no rows.
    /// </summary>
    /// <param name="descriptor">The column metadata of the described query.</param>
    DbDataReader CreateForSchemaOnly(ResultSetDescriptor descriptor);
}
