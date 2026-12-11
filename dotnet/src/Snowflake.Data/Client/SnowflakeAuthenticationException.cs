using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>Snowflake or the identity provider rejected the credentials, or the driver could not obtain them.</summary>
/// <remarks>
/// Covers login failures, MFA, OAuth and ID token errors, and failures of the browser, key-pair and workload
/// identity authenticators.
/// </remarks>
public sealed class SnowflakeAuthenticationException : SnowflakeConnectionException
{
    internal SnowflakeAuthenticationException(SnowflakeDbExceptionParts parts, bool requiresReauthentication)
        : base(parts, requiresReauthentication)
    {
    }
}
