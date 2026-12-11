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
    /// For backward compatibility, an invalid value of some parameters keeps the old driver's error code: an invalid
    /// <c>authenticator</c> maps to <see cref="SFError.UNKNOWN_AUTHENTICATOR"/>, and an invalid <c>private_key</c> or
    /// <c>private_key_file</c> to <see cref="SFError.JWT_ERROR_READING_PK"/>.
    /// </remarks>
    internal static SnowflakeException FromCore(ServiceException exception)
    {
        var error = exception.Error;
        return error.Kind switch
        {
            ErrorKind.MissingParameter => SnowflakeException.FromCore(exception,
                (_, message, queryId) => new SnowflakeDriverException(
                    SFError.MISSING_CONNECTION_PROPERTY, queryId, error.HasParameter ? error.Parameter : message)),
            ErrorKind.InvalidParameterValue when IsParameter(error, "authenticator") => new SnowflakeDriverException(
                SFError.UNKNOWN_AUTHENTICATOR, null, (error.HasParameterValue ? error.ParameterValue : error.Message).ToLowerInvariant()),
            ErrorKind.InvalidParameterValue when IsParameter(error, "private_key") || IsParameter(error, "private_key_file") =>
                SnowflakeException.FromCore(exception,
           (_, message, queryId) => new SnowflakeDriverException(SFError.JWT_ERROR_READING_PK, queryId, error.Parameter, message)),
            ErrorKind.InvalidParameterValue or ErrorKind.InvalidArgument => SnowflakeException.FromCore(exception,
                (_, message, queryId) => new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, queryId, message)),
            _ => SnowflakeException.FromCore(exception),
        };
    }

    private static bool IsParameter(DriverException error, string parameter) =>
        error.HasParameter && string.Equals(error.Parameter, parameter, StringComparison.OrdinalIgnoreCase);
}
