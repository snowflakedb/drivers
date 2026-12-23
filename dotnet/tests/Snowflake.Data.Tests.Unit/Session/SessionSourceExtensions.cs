using Snowflake.Data.Core.Session;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Session;

/// <summary>Acquires from a session source that a test expects to hand out a session.</summary>
internal static class SessionSourceExtensions
{
    private const string RetiredMessage = "The source is retired and returned no session.";

    /// <summary>Acquires a session, and throws when the source returns none because it is retired.</summary>
    internal static PooledSession AcquireSession(
        this ISessionSource source,
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options) =>
        source.Acquire(owner, driver, options) ?? throw new InvalidOperationException(RetiredMessage);

    /// <summary>Acquires a session asynchronously, and throws when the source returns none because it is retired.</summary>
    internal static async Task<PooledSession> AcquireSessionAsync(
        this ISessionSource source,
        ISnowflakeDbConnectionPoolPartition owner,
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken) =>
        await source.AcquireAsync(owner, driver, options, cancellationToken).ConfigureAwait(false)
        ?? throw new InvalidOperationException(RetiredMessage);
}
