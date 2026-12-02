using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>The server rejected a query or failed to run it.</summary>
/// <remarks>
/// <see cref="SnowflakeDbException.ErrorCode"/> and <see cref="SnowflakeDbException.SqlState"/> are the values the
/// server reported, for example 1003 and 42000 for a SQL compilation error.
/// </remarks>
public sealed class SnowflakeQueryException : SnowflakeDbException
{
    internal SnowflakeQueryException(SnowflakeDbExceptionParts parts)
        : base(parts)
    {
    }
}
