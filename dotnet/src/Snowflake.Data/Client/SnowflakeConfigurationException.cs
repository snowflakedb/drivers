using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>A connection parameter is missing or has a value the driver does not accept.</summary>
/// <remarks>
/// Covers the connection string, an unknown authenticator, and a TLS configuration that cannot be applied.
/// </remarks>
public sealed class SnowflakeConfigurationException : SnowflakeDbException
{
    internal SnowflakeConfigurationException(SnowflakeDbExceptionParts parts)
        : base(parts)
    {
    }
}
