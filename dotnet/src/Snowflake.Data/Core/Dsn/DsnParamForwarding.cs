namespace Snowflake.Data.Core.Dsn;

/// <summary>Whether a connection-string parameter is sent to sf_core.</summary>
internal enum DsnParamForwarding
{
    /// <summary>
    /// Sent to sf_core under the parameter's name, whatever casing or alias the builder holds the key in, with the value
    /// its handlers left in the builder. A parameter with read handlers is sent as the value they read, formatted by
    /// <see cref="DsnParser.FormatForCore{T}"/>. An empty value is not sent, and nothing is sent when the connection
    /// string sets no key sent to sf_core.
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
