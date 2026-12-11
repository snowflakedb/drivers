using Snowflake.Data.Core.Session;

namespace Snowflake.Data.Interfaces;

/// <summary>Reads the pool settings of one partition from its connection string.</summary>
internal interface IConnectionPoolConfigParser
{
    ConnectionPoolConfig Config { get; }

    /// <summary>Parses <paramref name="connectionString"/> and reads its pool settings.</summary>
    ConnectionPoolConfig Parse(string connectionString);

    /// <summary>Reads the pool settings of the parameters in <paramref name="store"/>.</summary>
    ConnectionPoolConfig Parse(IReadOnlyDsnParamStore store);
}
