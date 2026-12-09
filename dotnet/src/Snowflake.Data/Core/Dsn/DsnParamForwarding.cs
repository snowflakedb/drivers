namespace Snowflake.Data.Core.Dsn;

/// <summary>Whether a connection-string parameter is sent to sf_core.</summary>
internal enum DsnParamForwarding
{
    /// <summary>
    /// Sent to sf_core under the key the builder holds, with the value its handlers left in the builder. A key parsed
    /// from a connection string is lower-cased; a key set through the builder's indexer keeps its casing.
    /// </summary>
    Forwarded,

    /// <summary>Never sent; the driver does not support the parameter, and each drop is logged as a warning.</summary>
    Unsupported,

    /// <summary>
    /// Never sent under its own key; the parameter's handlers write the keys sf_core expects instead, and each drop is
    /// logged at debug level.
    /// </summary>
    Transposed,

    /// <summary>Never sent; the wrapper reads the parameter itself, and each drop is logged at debug level.</summary>
    WrapperOnly,
}
