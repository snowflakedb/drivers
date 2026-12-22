extern alias OldDriver;
using System.Data.Common;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;

namespace Snowflake.Data.Tests.E2E;

public static class QueryResultLookup
{
    public static DbDataReader GetResultsFromQueryId(DbCommand command, string queryId) => command switch
    {
        OldSnowflakeDbCommand old => old.GetResultsFromQueryId(queryId),
        NewSnowflakeDbCommand current => current.GetResultsFromQueryId(queryId),
        _ => throw new InvalidOperationException($"Unexpected command type {command.GetType()}"),
    };

    public static Task<DbDataReader> GetResultsFromQueryIdAsync(DbCommand command, string queryId, CancellationToken cancellationToken) => command switch
    {
        OldSnowflakeDbCommand old => old.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        NewSnowflakeDbCommand current => current.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {command.GetType()}"),
    };
}
