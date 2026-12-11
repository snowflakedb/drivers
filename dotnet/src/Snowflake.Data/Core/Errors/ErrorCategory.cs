using Snowflake.Data.Client;

namespace Snowflake.Data.Core.Errors;

/// <summary>The kind of failure a carrier reports; it selects the public exception type.</summary>
internal enum ErrorCategory
{
    /// <summary>No narrower category applies; surfaces as <see cref="SnowflakeDbException"/>.</summary>
    General,

    /// <summary>The connection or its session failed; surfaces as <see cref="SnowflakeConnectionException"/>.</summary>
    Connection,

    /// <summary>Snowflake or the identity provider rejected the credentials; surfaces as <see cref="SnowflakeAuthenticationException"/>.</summary>
    Authentication,

    /// <summary>A connection parameter is missing or invalid; surfaces as <see cref="SnowflakeConfigurationException"/>.</summary>
    Configuration,

    /// <summary>The server rejected or failed a query; surfaces as <see cref="SnowflakeQueryException"/>.</summary>
    Query,

    /// <summary>A PUT or GET transfer failed; surfaces as <see cref="SnowflakeFileTransferException"/>.</summary>
    FileTransfer,

    /// <summary>A value could not be converted; surfaces as <see cref="SnowflakeDataConversionException"/>.</summary>
    DataConversion,

    /// <summary>The operation is not supported; surfaces as <see cref="SnowflakeNotSupportedException"/>.</summary>
    NotSupported,
}
