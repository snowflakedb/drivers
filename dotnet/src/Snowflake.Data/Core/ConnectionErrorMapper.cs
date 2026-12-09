using Snowflake.Data.Core.Errors;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core;

/// <summary>Maps errors sf_core reports while it applies connection options or opens a connection onto carriers.</summary>
internal static class ConnectionErrorMapper
{
    /// <summary>
    /// Maps a missing parameter to <see cref="SFError.MISSING_CONNECTION_PROPERTY"/> and an invalid parameter or
    /// argument to <see cref="SFError.INVALID_CONNECTION_STRING"/>. Every other error kind is mapped by
    /// <see cref="SnowflakeException.FromCore(ServiceException)"/>.
    /// </summary>
    /// <remarks>
    /// The carrier keeps the query ID and the root cause the way <see cref="SnowflakeException.FromCore(ServiceException)"/>
    /// does, and for the same reason does not keep <paramref name="exception"/> as its inner exception.
    /// </remarks>
    internal static SnowflakeException FromCore(ServiceException exception) =>
        exception.Error.Kind switch
        {
            ErrorKind.MissingParameter => SnowflakeException.FromCore(
                exception,
                (error, message, queryId) => new SnowflakeDriverException(
                    SFError.MISSING_CONNECTION_PROPERTY, queryId, error.HasParameter ? error.Parameter : message)),
            ErrorKind.InvalidParameterValue or ErrorKind.InvalidArgument => SnowflakeException.FromCore(
                exception,
                (_, message, queryId) => new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, queryId, message)),
            _ => SnowflakeException.FromCore(exception),
        };
}
