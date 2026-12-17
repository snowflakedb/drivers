using System.Runtime.ExceptionServices;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>Opens and closes one session on a driver. It does not count the session.</summary>
internal static class SessionOpener
{
    /// <summary>
    /// Cleanup of a failed or cancelled acquire and the handle releases of a close are not tied to the caller's token.
    /// </summary>
    private static readonly CancellationToken CleanupToken = default;

    private static readonly ILogger s_logger = LoggerProvider.GetLogger<LogCategory>();

    /// <summary>
    /// Opens a session. A failure releases any handle this call created and then rethrows; a failure sf_core reports
    /// is rethrown as a carrier, except a cancellation.
    /// </summary>
    internal static (DatabaseHandle DbHandle, ConnectionHandle ConnHandle) Open(
        IDatabaseDriverService driver,
        SessionOptions options)
    {
        DatabaseHandle? dbHandle = null;
        ConnectionHandle? connHandle = null;
        try
        {
            dbHandle = driver.DatabaseNew(new DatabaseNewRequest()).DbHandle;
            driver.DatabaseInit(new DatabaseInitRequest { DbHandle = dbHandle });
            connHandle = driver.ConnectionNew(new ConnectionNewRequest()).ConnHandle;
            LogWarnings(options, driver.ConnectionSetOptions(SetOptions(connHandle, options)));
            driver.ConnectionInit(InitRequest(connHandle, dbHandle));
            return (dbHandle, connHandle);
        }
        catch (Exception exception)
        {
            ReleaseCreated(driver, dbHandle, connHandle);
            if (ToCarrier(exception) is { } carrier)
                throw carrier;

            throw;
        }
    }

    /// <summary>
    /// Opens a session. A failure releases any handle this call created and then rethrows; a failure sf_core reports
    /// is rethrown as a carrier, except a cancellation.
    /// </summary>
    internal static async Task<(DatabaseHandle DbHandle, ConnectionHandle ConnHandle)> OpenAsync(
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken)
    {
        DatabaseHandle? dbHandle = null;
        ConnectionHandle? connHandle = null;
        try
        {
            var dbNew = await driver.DatabaseNewAsync(new DatabaseNewRequest(), cancellationToken).ConfigureAwait(false);
            dbHandle = dbNew.DbHandle;
            await driver.DatabaseInitAsync(new DatabaseInitRequest { DbHandle = dbHandle }, cancellationToken).ConfigureAwait(false);
            var connNew = await driver.ConnectionNewAsync(new ConnectionNewRequest(), cancellationToken).ConfigureAwait(false);
            connHandle = connNew.ConnHandle;
            var setOptions = await driver.ConnectionSetOptionsAsync(SetOptions(connHandle, options), cancellationToken).ConfigureAwait(false);
            LogWarnings(options, setOptions);
            await driver.ConnectionInitAsync(InitRequest(connHandle, dbHandle), cancellationToken).ConfigureAwait(false);
            return (dbHandle, connHandle);
        }
        catch (Exception exception)
        {
            await ReleaseCreatedAsync(driver, dbHandle, connHandle, CleanupToken).ConfigureAwait(false);
            if (ToCarrier(exception) is { } carrier)
                throw carrier;

            throw;
        }
    }

    /// <summary>
    /// Closes the session. Each RPC runs. The first failure is rethrown after the others have run, as a carrier when
    /// sf_core reported it.
    /// </summary>
    internal static void Close(IDatabaseDriverService driver, DatabaseHandle dbHandle, ConnectionHandle connHandle)
    {
        Exception? first = null;
        Invoke(ref first, () => driver.ConnectionClose(new ConnectionCloseRequest { ConnHandle = connHandle }));
        Invoke(ref first, () => driver.ConnectionRelease(new ConnectionReleaseRequest { ConnHandle = connHandle }));
        Invoke(ref first, () => driver.DatabaseRelease(new DatabaseReleaseRequest { DbHandle = dbHandle }));
        if (first is not null)
            ExceptionDispatchInfo.Capture(first).Throw();
    }

    /// <summary>
    /// Closes the session. The logout honors <paramref name="cancellationToken"/>, and both handle releases run even when it
    /// is cancelled or fails. The first failure is rethrown after the others have run, as a carrier when sf_core reported it,
    /// except a cancellation.
    /// </summary>
    internal static async Task CloseAsync(
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        CancellationToken cancellationToken)
    {
        Exception? first = null;
        try
        {
            await driver.ConnectionCloseAsync(new ConnectionCloseRequest { ConnHandle = connHandle }, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception)
        {
            first = exception is ServiceException { Error.Kind: ErrorKind.Cancelled } ? exception : SnowflakeException.FromCoreOrOriginal(exception);
        }

        first = await InvokeAsync(
            first,
            token => driver.ConnectionReleaseAsync(new ConnectionReleaseRequest { ConnHandle = connHandle }, token),
            CleanupToken).ConfigureAwait(false);
        first = await InvokeAsync(
            first,
            token => driver.DatabaseReleaseAsync(new DatabaseReleaseRequest { DbHandle = dbHandle }, token),
            CleanupToken).ConfigureAwait(false);
        if (first is not null)
            ExceptionDispatchInfo.Capture(first).Throw();
    }

    private static void ReleaseCreated(IDatabaseDriverService driver, DatabaseHandle? dbHandle, ConnectionHandle? connHandle)
    {
        if (connHandle is not null)
            InvokeSwallowed(() => driver.ConnectionRelease(new ConnectionReleaseRequest { ConnHandle = connHandle }));

        if (dbHandle is not null)
            InvokeSwallowed(() => driver.DatabaseRelease(new DatabaseReleaseRequest { DbHandle = dbHandle }));
    }

    private static async Task ReleaseCreatedAsync(
        IDatabaseDriverService driver,
        DatabaseHandle? dbHandle,
        ConnectionHandle? connHandle,
        CancellationToken cancellationToken)
    {
        if (connHandle is not null)
        {
            await InvokeSwallowedAsync(
                token => driver.ConnectionReleaseAsync(new ConnectionReleaseRequest { ConnHandle = connHandle }, token),
                cancellationToken).ConfigureAwait(false);
        }

        if (dbHandle is not null)
        {
            await InvokeSwallowedAsync(
                token => driver.DatabaseReleaseAsync(new DatabaseReleaseRequest { DbHandle = dbHandle }, token),
                cancellationToken).ConfigureAwait(false);
        }
    }

    private static ConnectionSetOptionsRequest SetOptions(ConnectionHandle connHandle, SessionOptions options)
    {
        var request = new ConnectionSetOptionsRequest
        {
            ConnHandle = connHandle,
            NoConnectionDetails = options.NoConnectionDetails,
        };
        request.Options.Add(options.CoreOptions);
        return request;
    }

    private static void LogWarnings(SessionOptions options, ConnectionSetOptionsResponse response)
    {
        foreach (var warning in response.Warnings)
            options.Logger.CoreOptionWarning(warning.Parameter, warning.Message);
    }

    private static SnowflakeException? ToCarrier(Exception exception) => exception switch
    {
        ServiceException service when service.Error.Kind != ErrorKind.Cancelled => ConnectionErrorMapper.FromCore(service),
        TransportException transport => SnowflakeException.FromCore(transport),
        _ => null,
    };

    private static ConnectionInitRequest InitRequest(ConnectionHandle connHandle, DatabaseHandle dbHandle) =>
        new()
        {
            ConnHandle = connHandle,
            DbHandle = dbHandle,
            WrapperIdentity = DriverMetadata.WrapperIdentity,
        };

    private static void Invoke(ref Exception? first, Action action)
    {
        try
        {
            action();
        }
        catch (Exception exception)
        {
            var failure = SnowflakeException.FromCoreOrOriginal(exception);
            if (first is null)
                first = failure;
            else
                s_logger.SessionHandleReleaseFailed(failure);
        }
    }

    private static async Task<Exception?> InvokeAsync(
        Exception? first,
        Func<CancellationToken, Task> action,
        CancellationToken cancellationToken)
    {
        try
        {
            await action(cancellationToken).ConfigureAwait(false);
            return first;
        }
        catch (Exception exception)
        {
            var failure = SnowflakeException.FromCoreOrOriginal(exception);
            if (first is null)
                return failure;

            s_logger.SessionHandleReleaseFailed(failure);
            return first;
        }
    }

    private static void InvokeSwallowed(Action action)
    {
        try
        {
            action();
        }
        catch (Exception exception)
        {
            s_logger.SessionHandleReleaseFailed(SnowflakeException.FromCoreOrOriginal(exception));
        }
    }

    private static async Task InvokeSwallowedAsync(Func<CancellationToken, Task> action, CancellationToken cancellationToken)
    {
        try
        {
            await action(cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception)
        {
            s_logger.SessionHandleReleaseFailed(SnowflakeException.FromCoreOrOriginal(exception));
        }
    }

    private sealed class LogCategory
    {
    }
}
