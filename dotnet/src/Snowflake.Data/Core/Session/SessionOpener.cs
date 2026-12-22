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
    /// Cleanup of a failed or cancelled acquire, the context read after the login, and the handle releases of a close are
    /// not tied to the caller's token. The context read is answered from sf_core's cache without network I/O.
    /// </summary>
    internal static readonly CancellationToken CleanupToken = default;

    private static readonly ILogger s_logger = LoggerProvider.GetLogger<LogCategory>();

    /// <summary>
    /// Opens a session. A failure after the login logs the session out; a failure releases any handle this call created and
    /// then rethrows. A failure sf_core reports is rethrown as a carrier, except a cancellation.
    /// </summary>
    internal static (DatabaseHandle DbHandle, ConnectionHandle ConnHandle, SessionContext Context) Open(
        IDatabaseDriverService driver,
        SessionOptions options)
    {
        DatabaseHandle? dbHandle = null;
        ConnectionHandle? connHandle = null;
        ConnectionHandle? loggedIn = null;
        try
        {
            dbHandle = driver.DatabaseNew(new DatabaseNewRequest()).DbHandle;
            driver.DatabaseInit(new DatabaseInitRequest { DbHandle = dbHandle });
            connHandle = driver.ConnectionNew(new ConnectionNewRequest()).ConnHandle;
            LogWarnings(options, driver.ConnectionSetOptions(SetOptions(connHandle, options)));
            driver.ConnectionInit(InitRequest(connHandle, dbHandle));
            loggedIn = connHandle;
            var context = ReadContext(driver, connHandle);
            return (dbHandle, connHandle, context);
        }
        catch (Exception exception)
        {
            if (loggedIn is not null)
                InvokeSwallowed(() => driver.ConnectionClose(new ConnectionCloseRequest { ConnHandle = loggedIn }));

            ReleaseCreated(driver, dbHandle, connHandle);
            if (ToCarrier(exception) is { } carrier)
                throw carrier;

            throw;
        }
    }

    /// <summary>
    /// Opens a session. A failure after the login logs the session out; a failure releases any handle this call created and
    /// then rethrows. A failure sf_core reports is rethrown as a carrier, except a cancellation.
    /// </summary>
    internal static async Task<(DatabaseHandle DbHandle, ConnectionHandle ConnHandle, SessionContext Context)> OpenAsync(
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken)
    {
        DatabaseHandle? dbHandle = null;
        ConnectionHandle? connHandle = null;
        ConnectionHandle? loggedIn = null;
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
            loggedIn = connHandle;
            var context = await ReadContextAsync(driver, connHandle, CleanupToken).ConfigureAwait(false);
            return (dbHandle, connHandle, context);
        }
        catch (Exception exception)
        {
            if (loggedIn is not null)
            {
                await InvokeSwallowedAsync(
                    token => driver.ConnectionCloseAsync(new ConnectionCloseRequest { ConnHandle = loggedIn }, token),
                    CleanupToken).ConfigureAwait(false);
            }

            await ReleaseCreatedAsync(driver, dbHandle, connHandle, CleanupToken).ConfigureAwait(false);
            if (ToCarrier(exception) is { } carrier)
                throw carrier;

            throw;
        }
    }

    /// <summary>Reads the session context that sf_core currently reports for an open connection.</summary>
    internal static SessionContext ReadContext(IDatabaseDriverService driver, ConnectionHandle connHandle) =>
        SessionContext.From(driver.ConnectionGetInfo(InfoRequest(connHandle)));

    /// <summary>Reads the session context that sf_core currently reports for an open connection.</summary>
    internal static async Task<SessionContext> ReadContextAsync(
        IDatabaseDriverService driver,
        ConnectionHandle connHandle,
        CancellationToken cancellationToken)
    {
        var info = await driver.ConnectionGetInfoAsync(InfoRequest(connHandle), cancellationToken).ConfigureAwait(false);
        return SessionContext.From(info);
    }

    /// <summary>A <c>ConnectionGetInfo</c> request whose response leaves the session token and other secrets unset.</summary>
    internal static ConnectionGetInfoRequest InfoRequest(ConnectionHandle connHandle) =>
        new() { ConnHandle = connHandle, OmitCredentials = true };

    /// <summary>
    /// Closes the connection of a session. A failure leaves the handles allocated so the caller can retry, and is thrown as
    /// a carrier when sf_core reported it.
    /// </summary>
    internal static void CloseConnection(IDatabaseDriverService driver, ConnectionHandle connHandle)
    {
        try
        {
            driver.ConnectionClose(new ConnectionCloseRequest { ConnHandle = connHandle });
        }
        catch (Exception exception) when (exception is ServiceException or TransportException)
        {
            throw SnowflakeException.FromCoreOrOriginal(exception);
        }
    }

    /// <summary>
    /// Releases the handles of a session whose connection is closed. Both releases run. The first failure is rethrown after
    /// the other has run, as a carrier when sf_core reported it.
    /// </summary>
    internal static void ReleaseHandles(IDatabaseDriverService driver, DatabaseHandle dbHandle, ConnectionHandle connHandle)
    {
        Exception? first = null;
        Invoke(ref first, () => driver.ConnectionRelease(new ConnectionReleaseRequest { ConnHandle = connHandle }));
        Invoke(ref first, () => driver.DatabaseRelease(new DatabaseReleaseRequest { DbHandle = dbHandle }));
        if (first is not null)
            ExceptionDispatchInfo.Capture(first).Throw();
    }

    /// <summary>
    /// Closes the connection of a session. The logout honors <paramref name="cancellationToken"/>. A failure or a cancellation
    /// leaves the handles allocated so the caller can retry; a failure is thrown as a carrier when sf_core reported it.
    /// </summary>
    internal static async Task CloseConnectionAsync(
        IDatabaseDriverService driver,
        ConnectionHandle connHandle,
        CancellationToken cancellationToken)
    {
        try
        {
            await driver.ConnectionCloseAsync(new ConnectionCloseRequest { ConnHandle = connHandle }, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception) when (exception is ServiceException { Error.Kind: not ErrorKind.Cancelled } or TransportException)
        {
            throw SnowflakeException.FromCoreOrOriginal(exception);
        }
    }

    /// <summary>
    /// Releases the handles of a session whose connection is closed. Both releases run. The first failure is rethrown after
    /// the other has run, as a carrier when sf_core reported it.
    /// </summary>
    internal static async Task ReleaseHandlesAsync(
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        CancellationToken cancellationToken)
    {
        var first = await InvokeAsync(
            null,
            token => driver.ConnectionReleaseAsync(new ConnectionReleaseRequest { ConnHandle = connHandle }, token),
            cancellationToken).ConfigureAwait(false);
        first = await InvokeAsync(
            first,
            token => driver.DatabaseReleaseAsync(new DatabaseReleaseRequest { DbHandle = dbHandle }, token),
            cancellationToken).ConfigureAwait(false);
        if (first is not null)
            ExceptionDispatchInfo.Capture(first).Throw();
    }

    /// <summary>Closes the connection and releases every handle of a session. A failure is logged and does not stop the remaining calls.</summary>
    internal static void Discard(IDatabaseDriverService driver, DatabaseHandle dbHandle, ConnectionHandle connHandle)
    {
        try
        {
            CloseConnection(driver, connHandle);
        }
        catch (Exception exception)
        {
            s_logger.SessionCloseFailed(SnowflakeException.FromCoreOrOriginal(exception));
        }

        ReleaseCreated(driver, dbHandle, connHandle);
    }

    /// <summary>
    /// Closes the connection and releases every handle of a session, as <see cref="Discard"/> does, without blocking. The
    /// logout honors <paramref name="cancellationToken"/>; the handle releases run whatever the token.
    /// </summary>
    internal static async Task DiscardAsync(
        IDatabaseDriverService driver,
        DatabaseHandle dbHandle,
        ConnectionHandle connHandle,
        CancellationToken cancellationToken)
    {
        try
        {
            await CloseConnectionAsync(driver, connHandle, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception)
        {
            s_logger.SessionCloseFailed(SnowflakeException.FromCoreOrOriginal(exception));
        }

        await ReleaseCreatedAsync(driver, dbHandle, connHandle, CleanupToken).ConfigureAwait(false);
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
