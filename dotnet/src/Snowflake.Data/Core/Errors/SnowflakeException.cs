using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Errors;

/// <summary>
/// Internal exception for failures raised below the ADO.NET boundary. Public ADO.NET members catch it
/// and throw <see cref="ToPublicException"/> instead; a exception never reaches the caller.
/// </summary>
internal abstract class SnowflakeException : Exception, ISnowflakeException
{
    private string? _logMessage;

    private protected SnowflakeException(string message, string? queryId, Exception? innerException, ErrorTraits traits)
        : base(message, innerException)
    {
        QueryId = queryId;
        Category = traits.Category;
        IsTransient = traits.IsTransient;
        ReauthenticationRequired = traits.ReauthenticationRequired;
    }

    /// <summary>The message without the sf_core root cause; the logs render this one.</summary>
    internal string LogMessage
    {
        get => _logMessage ?? Message;
        private set => _logMessage = value;
    }

    /// <summary>Whether <see cref="Exception.Message"/> carries sf_core root cause text that <see cref="LogMessage"/> omits.</summary>
    internal bool CarriesRootCause => _logMessage is not null && _logMessage != Message;

    /// <summary>Snowflake query ID the failure belongs to, when known.</summary>
    internal string? QueryId { get; set; }

    /// <summary>The kind of failure, which selects the public exception type.</summary>
    internal ErrorCategory Category { get; }

    /// <summary>Whether retrying the operation that failed may succeed without any other change.</summary>
    internal bool IsTransient { get; }

    /// <summary>Whether the session cannot be renewed, so the caller has to open a new connection.</summary>
    internal bool ReauthenticationRequired { get; }

    /// <summary>The ANSI SQL state of the failure, when it has one.</summary>
    internal abstract string? SqlState { get; }

    /// <summary>The Snowflake vendor code of the failure.</summary>
    internal abstract int VendorCode { get; }

    /// <summary>The description of the failure the public exception carries.</summary>
    internal abstract string PublicMessage { get; }

    public virtual Exception ToPublicException() => PublicExceptionFactory.Create(this);

    /// <summary>Maps an error sf_core reported onto a carrier.</summary>
    /// <remarks>
    /// The carrier copies the fields it exposes and does not keep <paramref name="exception"/> as its inner
    /// exception: the message of a <see cref="ServiceException"/> is the whole <see cref="DriverException"/>,
    /// including the error trace, request ID and parameter values, none of which may reach the public exception
    /// or the logs. The root cause is the deepest error in the sf_core chain and is often the only one that says
    /// what failed, so the carrier's message ends with it unless the message already contains it.
    /// </remarks>
    internal static SnowflakeException FromCore(ServiceException exception) =>
        FromCore(exception, (error, message, queryId) => Build(error, message, queryId, ErrorClassification.TraitsOf(error)));

    /// <summary>Maps an error sf_core reported onto the carrier <paramref name="build"/> creates.</summary>
    /// <remarks>
    /// <paramref name="build"/> receives the error, its message ending with the root cause as in
    /// <see cref="FromCore(ServiceException)"/>, and its query ID. It is called a second time with the message
    /// without the root cause, for <see cref="LogMessage"/>, when the two differ.
    /// </remarks>
    internal static SnowflakeException FromCore(
        ServiceException exception,
        Func<DriverException, string, string?, SnowflakeException> build)
    {
        var error = exception.Error;
        var queryId = error.HasQueryId ? error.QueryId : null;
        var message = MessageWithRootCause(error);
        var carrier = build(error, message, queryId);
        if (message != error.Message)
            carrier.LogMessage = build(error, error.Message, queryId).Message;

        return carrier;
    }

    internal static SnowflakeException FromCore(TransportException exception) =>
        new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, exception, exception.Message);

    /// <summary>
    /// Maps any failure onto a carrier; a failure that is not a driver error is kept as the cause of an <see cref="SFError.INTERNAL_ERROR"/>
    /// whose message is <paramref name="internalMessage"/>, or the failure's own message when that is <see langword="null"/>.
    /// </summary>
    internal static SnowflakeException ToCarrier(Exception exception, string? internalMessage = null) => exception switch
    {
        SnowflakeException carrier => carrier,
        ServiceException service => FromCore(service),
        TransportException transport => FromCore(transport),
        _ => new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, exception, internalMessage ?? exception.Message),
    };

    /// <summary>
    /// Maps a <see cref="ServiceException"/> or a <see cref="TransportException"/> onto a carrier as the overloads that
    /// take them do, and returns any other exception unchanged.
    /// </summary>
    /// <remarks>
    /// The places that log or rethrow an exception from an sf_core call pass it through this method first, so a
    /// <see cref="ServiceException"/> message, which is the whole <see cref="DriverException"/>, reaches neither the log
    /// nor the caller.
    /// </remarks>
    internal static Exception FromCoreOrOriginal(Exception exception) => exception switch
    {
        ServiceException service => FromCore(service),
        TransportException transport => FromCore(transport),
        _ => exception,
    };

    private static SnowflakeException Build(DriverException error, string message, string? queryId, ErrorTraits traits) =>
        error.HasVendorCode
            ? new SnowflakeServerException(error.HasSqlState ? error.SqlState : null, error.VendorCode, message, queryId, traits)
            : new SnowflakeDriverException(SFError.INTERNAL_ERROR, traits, queryId, null, message);

    private static string MessageWithRootCause(DriverException error)
    {
        if (!error.HasRootCause || string.IsNullOrEmpty(error.RootCause) || error.Message.Contains(error.RootCause))
            return error.Message;

        return string.IsNullOrEmpty(error.Message) ? error.RootCause : $"{error.Message.TrimEnd('.')}. {error.RootCause}";
    }
}
