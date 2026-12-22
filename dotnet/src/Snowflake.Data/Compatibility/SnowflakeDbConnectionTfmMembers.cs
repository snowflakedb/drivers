#if !NETFRAMEWORK
using Snowflake.Data.Core;

namespace Snowflake.Data.Client;

public partial class SnowflakeDbConnection
{
    /// <summary>Switches the open session to <paramref name="databaseName"/> as <see cref="ChangeDatabase"/> does, without blocking.</summary>
    /// <exception cref="SnowflakeConnectionException">
    /// The connection is not open, or a close is in progress (<see cref="SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION"/>).
    /// </exception>
    /// <exception cref="SnowflakeDbException">Snowflake rejected the name, or the database could not be switched.</exception>
    /// <exception cref="OperationCanceledException">
    /// <paramref name="cancellationToken"/> was cancelled. The session may already have switched to the database.
    /// </exception>
    public override Task ChangeDatabaseAsync(string databaseName, CancellationToken cancellationToken = default) =>
        ChangeDatabaseCoreAsync(databaseName, cancellationToken);
}
#endif
