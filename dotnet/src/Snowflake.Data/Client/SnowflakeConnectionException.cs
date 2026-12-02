using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>The connection to Snowflake or its session failed.</summary>
/// <remarks>
/// Thrown for a session that no longer exists or cannot be renewed, and for a command run on a connection that is
/// not open. A failure caused by rejected credentials is a <see cref="SnowflakeAuthenticationException"/>.
/// </remarks>
public class SnowflakeConnectionException : SnowflakeDbException
{
    internal SnowflakeConnectionException(SnowflakeDbExceptionParts parts, bool requiresReauthentication)
        : base(parts)
    {
        RequiresReauthentication = requiresReauthentication;
    }

    /// <summary>
    /// Whether the session cannot be renewed automatically. When <see langword="true"/>, close the connection and
    /// open a new one.
    /// </summary>
    public bool RequiresReauthentication { get; }
}
