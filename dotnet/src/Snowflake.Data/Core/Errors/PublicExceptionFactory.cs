using Snowflake.Data.Client;

namespace Snowflake.Data.Core.Errors;

/// <summary>Builds the public exception for a carrier; the carrier's <see cref="SnowflakeException.Category"/> selects its type.</summary>
internal static class PublicExceptionFactory
{
    internal static SnowflakeDbException Create(SFError error, params object[] args) =>
        Create(new SnowflakeDriverException(error, null, args));

    internal static SnowflakeDbException Create(SnowflakeException carrier)
    {
        var parts = new SnowflakeDbExceptionParts(
            carrier.SqlState,
            carrier.VendorCode,
            carrier.PublicMessage,
            carrier.QueryId,
            carrier.InnerException,
            carrier.IsTransient);

        return carrier.Category switch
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
