using Snowflake.Data.Client;

namespace Snowflake.Data.Core.Errors;

/// <summary>Builds the public exception for a carrier; the carrier's <see cref="SnowflakeException.Category"/> selects its type.</summary>
internal static class PublicExceptionFactory
{
    private const string ConnectionFailureSqlState = "08006";

    internal static SnowflakeDbException Create(SFError error, params object[] args) =>
        Create(new SnowflakeDriverException(error, null, args));

    internal static SnowflakeDbException Create(SnowflakeException carrier) =>
        Create(carrier, carrier.Category, carrier.SqlState);

    /// <summary>Builds the public exception for a failure that stopped a connection from opening.</summary>
    /// <remarks>
    /// A failure of no narrower category becomes a <see cref="SnowflakeConnectionException"/> with SQL state 08006,
    /// connection failure, when it has no SQL state of its own. A failure of a narrower category, such as an
    /// authentication failure, keeps its type and SQL state.
    /// </remarks>
    internal static SnowflakeDbException CreateForFailedOpen(SnowflakeException carrier) =>
        carrier.Category == ErrorCategory.General
            ? Create(carrier, ErrorCategory.Connection, carrier.SqlState ?? ConnectionFailureSqlState)
            : Create(carrier);

    private static SnowflakeDbException Create(SnowflakeException carrier, ErrorCategory category, string? sqlState)
    {
        var parts = new SnowflakeDbExceptionParts(
            sqlState,
            carrier.VendorCode,
            carrier.PublicMessage,
            carrier.QueryId,
            carrier.InnerException,
            carrier.IsTransient);

        return category switch
        {
            ErrorCategory.Connection => new SnowflakeConnectionException(parts, carrier.ReauthenticationRequired),
            ErrorCategory.Authentication => new SnowflakeAuthenticationException(parts, carrier.ReauthenticationRequired),
            ErrorCategory.Configuration => new SnowflakeConfigurationException(parts),
            ErrorCategory.Query => new SnowflakeQueryException(parts),
            ErrorCategory.FileTransfer => new SnowflakeFileTransferException(parts),
            ErrorCategory.DataConversion => new SnowflakeDataConversionException(parts),
            ErrorCategory.NotSupported => new SnowflakeNotSupportedException(parts),
            _ => new SnowflakeDbException(parts),
        };
    }
}
