using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Core.Session;

/// <summary>
/// Closes and discards a <see cref="PooledSession"/> for a source. The source frees the session's count in the
/// <c>complete</c> callback, which runs once for each session that is closed or discarded.
/// </summary>
/// <remarks>
/// A call that finds another release of the same session running does not wait for it. A second release throws
/// <see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/>. A discard asks the running release to discard the session if
/// closing its connection fails, so the session is freed whichever call finishes last.
/// </remarks>
internal static class SessionRelease
{
    /// <summary>Starts a release of <paramref name="session"/>. Returns false when the session is no longer checked out.</summary>
    /// <exception cref="SnowflakeDriverException">
    /// Another call is releasing or discarding the session (<see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/>).
    /// </exception>
    internal static bool TryBegin(PooledSession session) => session.BeginRelease() switch
    {
        ReleaseStart.Begun => true,
        ReleaseStart.InProgress => throw new SnowflakeDriverException(SFError.CONNECTION_CLOSE_IN_PROGRESS, null),
        _ => false,
    };

    /// <summary>
    /// Closes the connection of a session whose release has begun, then releases both of its handles and calls
    /// <paramref name="complete"/>.
    /// </summary>
    /// <remarks>
    /// When closing the connection fails, the handles stay allocated, the session is releasable again, and the failure
    /// propagates. When a discard was requested meanwhile, the session is discarded before the failure propagates.
    /// When the connection closes and releasing a handle fails, the session is still completed and the first failure
    /// propagates. The session is marked <see cref="PooledSession.PreventPooling"/> before the logout is sent, so a retry
    /// after a failed close never keeps a session whose logout may have reached the server.
    /// </remarks>
    internal static void Close(PooledSession session, Action<PooledSession> complete)
    {
        session.PreventPooling = true;
        try
        {
            SessionOpener.CloseConnection(session.Driver, session.ConnHandle);
        }
        catch
        {
            if (!session.TryAbortRelease())
                DiscardBegun(session, complete);

            throw;
        }

        try
        {
            SessionOpener.ReleaseHandles(session.Driver, session.DbHandle, session.ConnHandle);
        }
        finally
        {
            complete(session);
        }
    }

    /// <summary>
    /// Closes a session as <see cref="Close"/> does, without blocking. The logout honors <paramref name="cancellationToken"/>;
    /// the handle releases, and a discard requested meanwhile, run whatever the token.
    /// </summary>
    internal static async Task CloseAsync(PooledSession session, Action<PooledSession> complete, CancellationToken cancellationToken)
    {
        session.PreventPooling = true;
        try
        {
            await SessionOpener.CloseConnectionAsync(session.Driver, session.ConnHandle, cancellationToken).ConfigureAwait(false);
        }
        catch
        {
            if (!session.TryAbortRelease())
                await DiscardBegunAsync(session, complete, SessionOpener.CleanupToken).ConfigureAwait(false);

            throw;
        }

        try
        {
            await SessionOpener.ReleaseHandlesAsync(session.Driver, session.DbHandle, session.ConnHandle, SessionOpener.CleanupToken).ConfigureAwait(false);
        }
        finally
        {
            complete(session);
        }
    }

    /// <summary>
    /// Discards <paramref name="session"/> unless it is already released. When another release of the session is running,
    /// this returns at once and that release discards the session if closing its connection fails.
    /// </summary>
    internal static void Discard(PooledSession session, Action<PooledSession> complete)
    {
        if (session.TryBeginDiscard())
            DiscardBegun(session, complete);
    }

    /// <summary>Discards <paramref name="session"/> as <see cref="Discard"/> does, without blocking. Failures are logged.</summary>
    internal static Task DiscardAsync(PooledSession session, Action<PooledSession> complete, CancellationToken cancellationToken) =>
        session.TryBeginDiscard()
            ? DiscardBegunAsync(session, complete, cancellationToken)
            : Task.CompletedTask;

    /// <summary>Discards a session whose release has begun and calls <paramref name="complete"/>. Failures are logged.</summary>
    internal static void DiscardBegun(PooledSession session, Action<PooledSession> complete)
    {
        try
        {
            SessionOpener.Discard(session.Driver, session.DbHandle, session.ConnHandle);
        }
        finally
        {
            complete(session);
        }
    }

    private static async Task DiscardBegunAsync(PooledSession session, Action<PooledSession> complete, CancellationToken cancellationToken)
    {
        try
        {
            await SessionOpener.DiscardAsync(session.Driver, session.DbHandle, session.ConnHandle, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            complete(session);
        }
    }
}
