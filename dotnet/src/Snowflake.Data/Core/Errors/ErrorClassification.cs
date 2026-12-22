using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Errors;

/// <summary>Assigns an <see cref="ErrorCategory"/> to the failures the driver reports.</summary>
internal static class ErrorClassification
{
    private static readonly HashSet<int> AuthenticationVendorCodes =
    [
        SFError.EXT_AUTHN_DENIED.GetErrorCode(),
        SFError.EXT_AUTHN_LOCKED.GetErrorCode(),
        SFError.EXT_AUTHN_TIMEOUT.GetErrorCode(),
        SFError.EXT_AUTHN_INVALID.GetErrorCode(),
        SFError.EXT_AUTHN_EXCEPTION.GetErrorCode(),
        SFError.EXT_OAUTH_ACCESS_TOKEN_EXPIRED.GetErrorCode(),
        SFError.EXT_OAUTH_ACCESS_TOKEN_INVALID.GetErrorCode(),
        SFError.ID_TOKEN_INVALID.GetErrorCode(),
    ];

    private static readonly int SessionGoneVendorCode = SFError.SESSION_GONE.GetErrorCode();

    /// <summary>The category of a failure the driver detected itself.</summary>
    internal static ErrorCategory Of(SFError error) => error switch
    {
        SFError.IDP_SSO_TOKEN_URL_MISMATCH or SFError.IDP_SAML_POSTBACK_NOTFOUND or SFError.IDP_SAML_POSTBACK_INVALID
            or SFError.BROWSER_RESPONSE_WRONG_METHOD or SFError.BROWSER_RESPONSE_INVALID_PREFIX or SFError.BROWSER_RESPONSE_TIMEOUT
            or SFError.BROWSER_RESPONSE_ERROR or SFError.INVALID_BROWSER_URL or SFError.JWT_ERROR_READING_PK
            or SFError.OAUTH_TOKEN_REQUEST_ERROR or SFError.WIF_ATTESTATION_ERROR or SFError.EXPERIMENTAL_AUTHENTICATION_DISABLED
            or SFError.EXT_AUTHN_DENIED or SFError.EXT_AUTHN_LOCKED or SFError.EXT_AUTHN_TIMEOUT or SFError.EXT_AUTHN_INVALID
            or SFError.EXT_AUTHN_EXCEPTION or SFError.EXT_OAUTH_ACCESS_TOKEN_EXPIRED or SFError.EXT_OAUTH_ACCESS_TOKEN_INVALID
            or SFError.ID_TOKEN_INVALID => ErrorCategory.Authentication,
        SFError.SESSION_GONE or SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION or SFError.CONNECTION_ALREADY_OPEN
            or SFError.TRANSACTION_ALREADY_ACTIVE or SFError.CONNECTION_BROKEN or SFError.CONNECTION_CLOSE_IN_PROGRESS => ErrorCategory.Connection,
        SFError.MISSING_CONNECTION_PROPERTY or SFError.INVALID_CONNECTION_STRING or SFError.INVALID_CONNECTION_PARAMETER_VALUE
            or SFError.UNKNOWN_AUTHENTICATOR or SFError.TLS_CONFIGURATION_NOT_SUPPORTED => ErrorCategory.Configuration,
        SFError.IO_ERROR_ON_GETPUT_COMMAND => ErrorCategory.FileTransfer,
        SFError.INVALID_DATA_CONVERSION or SFError.STRUCTURED_TYPE_READ_ERROR or SFError.STRUCTURED_TYPE_READ_DETAILED_ERROR => ErrorCategory.DataConversion,
        SFError.UNSUPPORTED_FEATURE or SFError.UNSUPPORTED_PLATFORM or SFError.UNSUPPORTED_DOTNET_TYPE
            or SFError.UNSUPPORTED_SNOWFLAKE_TYPE_FOR_PARAM or SFError.PUT_FROM_MEMORY_BINDINGS_NOT_SUPPORTED => ErrorCategory.NotSupported,
        _ => ErrorCategory.General,
    };

    /// <summary>
    /// Whether <paramref name="failure"/> shows that the session the operation ran on cannot be used again: the server
    /// reported it gone (<see cref="SFError.SESSION_GONE"/>), or it cannot be renewed without a new login.
    /// </summary>
    internal static bool EndsSession(SnowflakeException failure) =>
        failure.VendorCode == SessionGoneVendorCode || failure.ReauthenticationRequired;

    /// <summary>The traits of a failure sf_core reported.</summary>
    internal static ErrorTraits TraitsOf(DriverException error) =>
        new(CategoryOf(error), IsTransient(error), error.ReauthenticationRequired);

    /// <remarks>
    /// Authentication takes precedence over a session that needs reauthentication, which takes precedence over the
    /// error kind. A vendor code outside the authentication and session codes marks a query failure.
    /// </remarks>
    private static ErrorCategory CategoryOf(DriverException error) => error switch
    {
        { Kind: ErrorKind.AuthenticationError or ErrorKind.LoginError } => ErrorCategory.Authentication,
        { HasVendorCode: true } when AuthenticationVendorCodes.Contains(error.VendorCode) => ErrorCategory.Authentication,
        { ReauthenticationRequired: true } => ErrorCategory.Connection,
        { HasVendorCode: true } when error.VendorCode == SessionGoneVendorCode => ErrorCategory.Connection,
        { Kind: ErrorKind.MissingParameter or ErrorKind.InvalidParameterValue } => ErrorCategory.Configuration,
        { Kind: ErrorKind.LocalFileNotFound or ErrorKind.RemoteFileNotFound or ErrorKind.AmbiguousRemoteFile or ErrorKind.UnsupportedCompression } => ErrorCategory.FileTransfer,
        { Kind: ErrorKind.Io, IoClass: IoClass.FileUpload or IoClass.FileDownload or IoClass.NoSpaceLeft } => ErrorCategory.FileTransfer,
        { Kind: ErrorKind.NotImplemented } => ErrorCategory.NotSupported,
        { Kind: ErrorKind.QueryFailed } or { HasVendorCode: true } => ErrorCategory.Query,
        _ => ErrorCategory.General,
    };

    /// <summary>Whether retrying the operation that failed with <paramref name="error"/> may succeed without any other change.</summary>
    private static bool IsTransient(DriverException error) =>
        error is { Kind: ErrorKind.Timeout } or { Kind: ErrorKind.Io, IoClass: IoClass.Network };
}
