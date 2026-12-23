using Snowflake.Data.Proto;

namespace Snowflake.Data.Interfaces;

/// <summary>
/// Interprets one <see cref="ResultSetDescriptor"/> for ADO.NET: the rows-affected count, column lookup by name,
/// and the session settings its columns are read with.
/// </summary>
internal interface IResultSetInterpreter
{
    internal delegate IResultSetInterpreter GetResultSetInterpreter(ResultSetDescriptor descriptor);

    /// <summary>
    /// The value <see cref="System.Data.Common.DbCommand.ExecuteNonQuery"/> returns: sf_core's count,
    /// 0 when sf_core reports none, -1 when it does not fit in an <see cref="int"/>.
    /// </summary>
    int CalculateUpdateCount();

    /// <summary>
    /// The value <see cref="System.Data.Common.DbDataReader.RecordsAffected"/> reports: sf_core's count,
    /// -1 when sf_core reports none, or it does not fit in an <see cref="int"/>.
    /// </summary>
    int CalculateRecordsAffected();

    /// <summary>
    /// Finds the first column whose name equals <paramref name="name"/> ordinally, falling back to the first
    /// case-insensitive match.
    /// </summary>
    /// <param name="name">The column name to look up.</param>
    /// <param name="ordinal">The column's ordinal when found; otherwise -1.</param>
    /// <returns>False when no column has that name.</returns>
    internal bool TryGetOrdinal(string name, out int ordinal);

    /// <summary>
    /// The time zone the TIMESTAMP_LTZ columns of this result are read in. sf_core is asked for the session's
    /// TIMEZONE only when the connection honors it and the result has a TIMESTAMP_LTZ column; otherwise this
    /// returns <see cref="TimeZoneInfo.Local"/>.
    /// </summary>
    internal Task<TimeZoneInfo> SessionTimeZoneAsync(IConnectionHandleWrapper connection,
        IDatabaseDriverService driverService, CancellationToken cancellationToken);

    /// <summary>
    /// The session's DATE_OUTPUT_FORMAT, asked of sf_core only when this result has a DATE column. A missing or
    /// empty value is null.
    /// </summary>
    internal Task<string?> DateOutputFormatAsync(IConnectionHandleWrapper connection,
        IDatabaseDriverService driverService, CancellationToken cancellationToken);
}
