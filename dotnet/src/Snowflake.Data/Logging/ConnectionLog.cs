using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Logging;

/// <summary>Log events for opening a connection and resolving its connection string.</summary>
internal static partial class ConnectionLog
{
    private const int EventIdBase = 2000;

    /// <summary>A connection-string parameter the driver does not support was dropped.</summary>
    [LoggerMessage(EventId = EventIdBase + 1, Level = LogLevel.Warning,
        Message = "Connection parameter {Parameter} is not supported by this driver and is ignored")]
    internal static partial void UnsupportedParameterIgnored(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter was not sent under its own key because its handlers wrote other keys.</summary>
    [LoggerMessage(EventId = EventIdBase + 6, Level = LogLevel.Debug,
        Message = "Connection parameter {Parameter} is applied through the options derived from it, not sent itself")]
    internal static partial void TransposedParameterNotSent(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter the wrapper reads itself was not sent to sf_core.</summary>
    [LoggerMessage(EventId = EventIdBase + 7, Level = LogLevel.Debug,
        Message = "Connection parameter {Parameter} is read by the driver, not sent to the server")]
    internal static partial void WrapperOnlyParameterNotSent(this ILogger logger, string parameter);

    /// <summary>A connection-string parameter is set to an empty value, so the driver uses its default.</summary>
    [LoggerMessage(EventId = EventIdBase + 8, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is empty. Using the default value.")]
    internal static partial void EmptyParameterUsesDefault(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is set to zero, which the driver reads as no timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 9, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is 0. Timeout will be infinite")]
    internal static partial void ZeroTimeoutIsInfinite(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is set to a negative number, which the driver reads as no timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 10, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is negative. Timeout will be infinite")]
    internal static partial void NegativeTimeoutIsInfinite(this ILogger logger, string parameter);

    /// <summary>A timeout parameter is below its minimum, so the driver uses the minimum.</summary>
    [LoggerMessage(EventId = EventIdBase + 11, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is less than the allowed minimum value of {Minimum}. Using the minimum")]
    internal static partial void TimeoutRaisedToMinimum(this ILogger logger, string parameter, TimeSpan minimum);

    /// <summary>Pooling is off by default for an authentication method that the pool does not handle well.</summary>
    [LoggerMessage(EventId = EventIdBase + 12, Level = LogLevel.Information,
        Message = "Disabling connection pooling for {Authentication} authentication")]
    internal static partial void PoolingDisabledForAuthentication(this ILogger logger, string authentication);

    /// <summary>Pooling is explicitly enabled for an authentication method that the pool does not handle well.</summary>
    [LoggerMessage(EventId = EventIdBase + 13, Level = LogLevel.Warning,
        Message = "Connection pooling is enabled for {Authentication} authentication which is not recommended")]
    internal static partial void PoolingNotRecommendedForAuthentication(this ILogger logger, string authentication);

    /// <summary>A key is set more than once in the connection string, so the driver uses its last value.</summary>
    [LoggerMessage(EventId = EventIdBase + 14, Level = LogLevel.Error,
        Message = "Parameter {Parameter} is set more than once in the connection string. The last value is used.")]
    internal static partial void RepeatedParameterUsesLastValue(this ILogger logger, string parameter);

    /// <summary>The pool's wait for an idle session is zero, so a request never waits.</summary>
    [LoggerMessage(EventId = EventIdBase + 15, Level = LogLevel.Warning,
        Message = "Waiting for idle session timeout is 0. There will be no waiting for idle session.")]
    internal static partial void IdleSessionWaitIsZero(this ILogger logger);

    /// <summary>The connection timeout exceeds the retry timeout, so the driver uses the retry timeout.</summary>
    [LoggerMessage(EventId = EventIdBase + 16, Level = LogLevel.Warning,
        Message = "Connection timeout greater than retry timeout. Setting connection time same as retry timeout")]
    internal static partial void ConnectionTimeoutCappedByRetryTimeout(this ILogger logger);

    /// <summary>The connection uses a scheme other than https.</summary>
    [LoggerMessage(EventId = EventIdBase + 17, Level = LogLevel.Warning,
        Message = "Insecure {Parameter} property value. Http protocol is not secure.")]
    internal static partial void InsecureScheme(this ILogger logger, string parameter);

    /// <summary>A boolean parameter whose value is not a boolean was dropped, so its default applies.</summary>
    [LoggerMessage(EventId = EventIdBase + 18, Level = LogLevel.Warning,
        Message = "Unable to parse property {Parameter}. The default value is used.")]
    internal static partial void InvalidBooleanParameterIgnored(this ILogger logger, string parameter);

    /// <summary>Both a private key and a private key file are set, so the key is dropped.</summary>
    [LoggerMessage(EventId = EventIdBase + 19, Level = LogLevel.Warning,
        Message = "Both {FileParameter} and {KeyParameter} are set. {KeyParameter} is ignored and the key is read from the file.")]
    internal static partial void PrivateKeyIgnoredForFile(this ILogger logger, string fileParameter, string keyParameter);

    /// <summary>The console login flow was requested; the driver always asks Snowflake for the identity provider's login URL.</summary>
    [LoggerMessage(EventId = EventIdBase + 20, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is false, but the console login flow is not supported. The identity provider's login URL is used.")]
    internal static partial void ConsoleLoginNotSupported(this ILogger logger, string parameter);

    /// <summary>A parameter is deprecated in favor of another.</summary>
    [LoggerMessage(EventId = EventIdBase + 21, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is deprecated. Use {Replacement}.")]
    internal static partial void DeprecatedParameter(this ILogger logger, string parameter, string replacement);

    /// <summary>The retry count is zero, which the driver reads as no limit.</summary>
    [LoggerMessage(EventId = EventIdBase + 22, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is 0. Retry count will be infinite")]
    internal static partial void MaxHttpRetriesIsZero(this ILogger logger, string parameter);

    /// <summary>The retry count is below its minimum, so the driver uses the minimum.</summary>
    [LoggerMessage(EventId = EventIdBase + 23, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is less than the allowed minimum value of {Minimum}. Using the minimum")]
    internal static partial void MaxHttpRetriesRaisedToMinimum(this ILogger logger, string parameter, int minimum);

    /// <summary>An entry of the list of hosts that bypass the proxy uses a wildcard sf_core has no equivalent for, so it is dropped.</summary>
    [LoggerMessage(EventId = EventIdBase + 24, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} has the entry {Entry}, which uses an unsupported wildcard. The entry is ignored.")]
    internal static partial void NonProxyHostEntryNotSupported(this ILogger logger, string parameter, string entry);

    /// <summary>A connection-string key is not a parameter of the driver, so it is not sent.</summary>
    [LoggerMessage(EventId = EventIdBase + 25, Level = LogLevel.Warning,
        Message = "Connection parameter {Parameter} is not recognized and is ignored")]
    internal static partial void UnknownParameterNotSent(this ILogger logger, string parameter);

    /// <summary>An entry of the list of hosts that bypass the proxy has a character a host cannot contain, so it is dropped.</summary>
    /// <remarks>The entry itself is not logged, because it may contain line breaks.</remarks>
    [LoggerMessage(EventId = EventIdBase + 26, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} has an entry with a character a host name cannot contain. The entry is ignored.")]
    internal static partial void NonProxyHostEntryNotAHost(this ILogger logger, string parameter);

    /// <summary>The certificate revocation check mode is <c>NATIVE</c>, which the driver does not support, so it uses <c>ENABLED</c>.</summary>
    [LoggerMessage(EventId = EventIdBase + 27, Level = LogLevel.Warning,
        Message = "Parameter {Parameter} is NATIVE, which is not supported. ENABLED is used.")]
    internal static partial void CertRevocationNativeUsesEnabled(this ILogger logger, string parameter);

    /// <summary>sf_core reported a warning while it applied the connection options.</summary>
    [LoggerMessage(EventId = EventIdBase + 2, Level = LogLevel.Warning,
        Message = "Connection option {Parameter}: {Warning}")]
    internal static partial void CoreOptionWarning(this ILogger logger, string parameter, string warning);

    /// <summary>Opening the connection failed.</summary>
    [LoggerMessage(EventId = EventIdBase + 3, Level = LogLevel.Error, Message = "Opening the connection failed")]
    internal static partial void OpenFailed(this ILogger logger, Exception exception);

    /// <summary>The connection was closed while it was opening, and releasing the session the open acquired failed.</summary>
    [LoggerMessage(EventId = EventIdBase + 28, Level = LogLevel.Warning,
        Message = "Releasing the session of an open that finished after the connection was closed failed")]
    internal static partial void LateOpenReleaseFailed(this ILogger logger, Exception exception);
}
