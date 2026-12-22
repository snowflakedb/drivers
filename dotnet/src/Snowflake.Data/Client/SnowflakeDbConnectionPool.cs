using System.Collections.Concurrent;
using System.Security;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Client;

/// <summary>
/// Partitions of the connection pool and the static API that addresses them.
/// </summary>
/// <remarks>
/// An instance is one partition, created by a <see cref="PartitionRegistry"/>.
/// The static members delegate to <see cref="Default"/>.
/// <see cref="GetPool"/> and <see cref="SnowflakeDbSessionPool"/> remain for callers of the legacy
/// connector and are obsolete. A null connection string throws <see cref="ArgumentNullException"/>.
/// A new partition reads its pool settings from the connection string. Opening a connection acquires a
/// session from the partition, and closing it releases that session. A partition with pooling enabled keeps
/// released sessions idle and hands them out again, up to <see cref="MaxPoolSize"/>. A session whose login identity
/// sf_core reads from a file is closed on release, so every open reads the file again: the connection string sends
/// sf_core no connection setting or names a <c>connections.toml</c> profile, or it sets <c>token_file_path</c>.
/// <see cref="ClearAllPools"/> removes every partition and closes the sessions they release later.
/// </remarks>
public class SnowflakeDbConnectionPool : ISnowflakeDbConnectionPoolPartition
{
    /// <summary>The obsolete message on <see cref="GetPool"/> and <see cref="SnowflakeDbSessionPool"/>.</summary>
    internal const string SessionPoolObsoleteMessage =
        $"Use {nameof(GetPoolPartition)} and its properties. SnowflakeDbSessionPool will be removed in the next major version.";

    private const string GlobalSetterMessage =
        "You cannot change connection pool parameters for all the pools. Instead you can change it on a particular pool";

    private static readonly PartitionRegistry s_default = new(ConnectionPoolConfigParser.Instance);

    private readonly PoolKey _key;
    private readonly ConnectionPoolConfig _config;
    private readonly ISessionSource _source;

    /// <summary>Creates a partition for <paramref name="key"/> with <paramref name="config"/> that gets its sessions from <paramref name="source"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="config"/> or <paramref name="source"/> is null.</exception>
    /// <exception cref="ArgumentException">Thrown when <paramref name="source"/> is already bound to another partition.</exception>
    internal SnowflakeDbConnectionPool(PoolKey key, ConnectionPoolConfig config, ISessionSource source)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(config, nameof(config));
        ArgumentNullExceptionHelper.ThrowIfNull(source, nameof(source));
        _key = key;
        _config = config;
        _source = source;
        source.Bind(this);
    }

    /// <summary>Configured maximum number of sessions.</summary>
    public int MaxPoolSize => _config.MaxPoolSize;

    /// <summary>Configured minimum number of sessions.</summary>
    public int MinPoolSize => _config.MinPoolSize;

    public int CurrentPoolSize => _source.CurrentSize;

    /// <summary>Whether this partition pools sessions.</summary>
    public bool PoolingEnabled => _config.PoolingEnabled;

    /// <summary>How long a session may stay in this partition.</summary>
    public TimeSpan ExpirationTimeout => _config.ExpirationTimeout;

    /// <summary>How long opening a session may take.</summary>
    public TimeSpan ConnectionTimeout => _config.ConnectionTimeout;

    /// <summary>How long a request waits for an idle session.</summary>
    public TimeSpan WaitingForIdleSessionTimeout => _config.WaitingForIdleSessionTimeout;

    /// <summary>How a session is treated after its session context changes.</summary>
    public ChangedSessionBehavior ChangedSession => _config.ChangedSession;

    /// <summary>The registry the static members delegate to.</summary>
    internal static PartitionRegistry Default => s_default;

    /// <summary>The key that selects this partition.</summary>
    internal PoolKey Key => _key;

    /// <summary>
    /// Removes every partition in <see cref="Default"/> and closes its idle sessions. A connection that is open in a
    /// removed partition closes its session on close, and a caller waiting for a session there fails as on a wait
    /// timeout.
    /// </summary>
    public static void ClearAllPools() => s_default.ClearAll();

    /// <summary>Always throws <see cref="Exception"/>; pool sizes are set per pool.</summary>
    /// <exception cref="Exception">Thrown with the legacy message. Pool sizes are set per pool.</exception>
    public static void SetMaxPoolSize(int maxPoolSize) =>
        throw new Exception(GlobalSetterMessage);

    /// <summary>
    /// Returns the maximum pool size shared by every partition, or the default when none exist.
    /// </summary>
    /// <remarks>Differing maximum sizes throw a <see cref="SnowflakeDbException"/> with <see cref="SFError.INCONSISTENT_RESULT_ERROR"/>.</remarks>
    public static int GetMaxPoolSize()
    {
        try
        {
            return s_default.UniformMaxPoolSize();
        }
        catch (SnowflakeDriverException carrier)
        {
            throw carrier.ToPublicException();
        }
    }

    /// <summary>Always throws <see cref="Exception"/>; the expiration timeout is set per pool.</summary>
    /// <exception cref="Exception">Thrown with the legacy message. The expiration timeout is set per pool.</exception>
    public static void SetTimeout(long connectionTimeout) =>
        throw new Exception(GlobalSetterMessage);

    /// <summary>
    /// Returns the session expiration timeout shared by every partition, in seconds, or the default when none exist.
    /// </summary>
    /// <remarks>Differing expiration timeouts throw a <see cref="SnowflakeDbException"/> with <see cref="SFError.INCONSISTENT_RESULT_ERROR"/>.</remarks>
    public static long GetTimeout()
    {
        try
        {
            return s_default.UniformTimeoutSeconds();
        }
        catch (SnowflakeDriverException carrier)
        {
            throw carrier.ToPublicException();
        }
    }

    /// <summary>Returns the number of sessions across all partitions.</summary>
    public static int GetCurrentPoolSize() => s_default.CurrentPoolSize();

    /// <summary>Always throws <see cref="Exception"/>; pooling is set per pool.</summary>
    /// <exception cref="Exception">Thrown with the legacy message. Pooling is set per pool.</exception>
    public static bool SetPooling(bool isEnable) =>
        throw new Exception(GlobalSetterMessage);

    /// <summary>Returns whether pooling is enabled. This getter always returns true and does not read a partition.</summary>
    public static bool GetPooling() => true;

    // TODO(SNOW-4628635): both GetPool overloads are obsolete so that the pool API converges on
    // partitions (GetPoolPartition and the instance properties). Migrating may cost callers more than
    // the naming gains and slow adoption. The private and public preview release review weighs it with
    // the other behavior differences: if only a few remain, the obsolescence is lifted; otherwise it
    // stays until a breaking-change release removes both overloads.
    /// <summary>
    /// Returns the legacy pool view of the partition for <paramref name="connectionString"/>.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    [Obsolete(SessionPoolObsoleteMessage)]
    public static SnowflakeDbSessionPool GetPool(string connectionString) =>
        new(GetPoolPartition(connectionString));

    /// <summary>
    /// Returns the legacy pool view of the partition for <paramref name="connectionString"/> and the secrets.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">
    /// Thrown when a secret is longer than <c>int.MaxValue / 2</c> characters.
    /// </exception>
    /// <remarks>
    /// A non-empty secret selects a partition that no connection opens a session in, as described on
    /// <see cref="GetPoolPartition(string, SecureString, SecureString, SecureString)"/>.
    /// </remarks>
    [Obsolete(SessionPoolObsoleteMessage)]
    public static SnowflakeDbSessionPool GetPool(
        string connectionString,
        SecureString? password,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        new(GetPoolPartition(connectionString, password, oauthClientSecret, token));

    /// <summary>Returns the partition for <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static SnowflakeDbConnectionPool GetPoolPartition(string connectionString) =>
        GetPoolPartition(connectionString, null, null, null);

    /// <summary>
    /// Returns the partition for <paramref name="connectionString"/> and the secrets.
    /// A null or empty secret is absent.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">
    /// Thrown when a secret is longer than <c>int.MaxValue / 2</c> characters.
    /// </exception>
    /// <remarks>
    /// <para>
    /// The connection string is resolved and validated as it is for a connection, so a missing or invalid connection
    /// setting throws too, not only an invalid pool setting. The exception is a <see cref="SnowflakeDbException"/>, or
    /// the subclass for the failure's category.
    /// </para>
    /// <para>
    /// A connection takes its partition from the connection string alone, because it cannot carry a
    /// <see cref="SecureString"/> secret. A non-empty secret therefore selects a partition that no connection opens a
    /// session in.
    /// </para>
    /// </remarks>
    public static SnowflakeDbConnectionPool GetPoolPartition(
        string connectionString,
        SecureString? password,
        SecureString? oauthClientSecret = null,
        SecureString? token = null)
    {
        var key = PoolKeyFactory.From(connectionString, password, oauthClientSecret, token);
        try
        {
            return s_default.GetOrCreate(key);
        }
        catch (SnowflakeDriverException carrier)
        {
            throw carrier.ToPublicException();
        }
    }

    /// <summary>Returns whether pooling is enabled for the partition of <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static bool GetPooling(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).PoolingEnabled;

    /// <summary>Returns the minimum size of the partition for <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static int GetMinPoolSize(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).MinPoolSize;

    /// <summary>Returns the maximum size of the partition for <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static int GetMaxPoolSize(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).MaxPoolSize;

    /// <summary>Returns the number of sessions in the partition for <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static int GetCurrentPoolSize(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).CurrentPoolSize;

    /// <summary>
    /// Returns the session expiration timeout of the partition for <paramref name="connectionString"/>, in seconds.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static long GetExpirationTimeout(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        PoolTimeout.ToWholeSeconds(
            GetPoolPartition(connectionString, password, oauthClientSecret, token).ExpirationTimeout,
            mapInfiniteToMinusOne: true);

    /// <summary>
    /// Returns the connection timeout of the partition for <paramref name="connectionString"/>, in seconds.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static long GetConnectionTimeout(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        PoolTimeout.ToWholeSeconds(
            GetPoolPartition(connectionString, password, oauthClientSecret, token).ConnectionTimeout,
            mapInfiniteToMinusOne: true);

    /// <summary>
    /// Returns how long the partition for <paramref name="connectionString"/> waits for an idle session, in seconds.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static long GetWaitForIdleSessionTimeout(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        PoolTimeout.ToWholeSeconds(
            GetPoolPartition(connectionString, password, oauthClientSecret, token).WaitingForIdleSessionTimeout,
            mapInfiniteToMinusOne: false);

    /// <summary>Clears the partition for <paramref name="connectionString"/>.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static void ClearPool(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).Clear();

    /// <summary>
    /// Returns what the partition for <paramref name="connectionString"/> does with a session whose context changed.
    /// </summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="connectionString"/> is null.</exception>
    public static ChangedSessionBehavior GetChangedSession(
        string connectionString,
        SecureString? password = null,
        SecureString? oauthClientSecret = null,
        SecureString? token = null) =>
        GetPoolPartition(connectionString, password, oauthClientSecret, token).ChangedSession;

    public void Clear() => _source.Clear();

    PooledSession ISnowflakeDbConnectionPoolPartition.Acquire(IDatabaseDriverService driver, SessionOptions options) =>
        Acquire(driver, options);

    Task<PooledSession> ISnowflakeDbConnectionPoolPartition.AcquireAsync(
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken) =>
        AcquireAsync(driver, options, cancellationToken);

    void ISnowflakeDbConnectionPoolPartition.Release(PooledSession session) => Release(session);

    Task ISnowflakeDbConnectionPoolPartition.ReleaseAsync(PooledSession session, CancellationToken cancellationToken) =>
        ReleaseAsync(session, cancellationToken);

    void ISnowflakeDbConnectionPoolPartition.Discard(PooledSession session) => Discard(session);

    Task ISnowflakeDbConnectionPoolPartition.DiscardAsync(PooledSession session, CancellationToken cancellationToken) =>
        DiscardAsync(session, cancellationToken);

    /// <inheritdoc cref="ISnowflakeDbConnectionPoolPartition.Acquire"/>
    internal PooledSession Acquire(IDatabaseDriverService driver, SessionOptions options) =>
        ExcludeFileIdentitySessionFromPooling(_source.Acquire(this, driver, options), options);

    /// <inheritdoc cref="ISnowflakeDbConnectionPoolPartition.AcquireAsync"/>
    internal async Task<PooledSession> AcquireAsync(
        IDatabaseDriverService driver,
        SessionOptions options,
        CancellationToken cancellationToken) =>
        ExcludeFileIdentitySessionFromPooling(
            await _source.AcquireAsync(this, driver, options, cancellationToken).ConfigureAwait(false),
            options);

    /// <inheritdoc cref="ISnowflakeDbConnectionPoolPartition.Release"/>
    internal void Release(PooledSession session)
    {
        ThrowIfNotOwner(session);
        _source.Release(session);
    }

    /// <inheritdoc cref="ISnowflakeDbConnectionPoolPartition.ReleaseAsync"/>
    internal Task ReleaseAsync(PooledSession session, CancellationToken cancellationToken)
    {
        ThrowIfNotOwner(session);
        return _source.ReleaseAsync(session, cancellationToken);
    }

    /// <summary>
    /// Discards <paramref name="session"/> through the partition that created it, whichever partition receives the call.
    /// </summary>
    internal void Discard(PooledSession session)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (ReferenceEquals(session.Partition, this))
            _source.Discard(session);
        else
            session.Partition.Discard(session);
    }

    /// <summary>Discards <paramref name="session"/> as <see cref="Discard"/> does, without blocking.</summary>
    internal Task DiscardAsync(PooledSession session, CancellationToken cancellationToken)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        return ReferenceEquals(session.Partition, this)
            ? _source.DiscardAsync(session, cancellationToken)
            : session.Partition.DiscardAsync(session, cancellationToken);
    }

    /// <summary>
    /// Closes the idle sessions and stops this partition for good, once its registry no longer returns it. A session
    /// released later is closed instead of kept.
    /// </summary>
    internal void Retire() => _source.Retire();

    private static PooledSession ExcludeFileIdentitySessionFromPooling(PooledSession session, SessionOptions options)
    {
        if (options.ReadsIdentityFromFile)
            session.PreventPooling = true;

        return session;
    }

    private void ThrowIfNotOwner(PooledSession session)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(session, nameof(session));
        if (!ReferenceEquals(session.Partition, this))
            throw new InvalidOperationException("A session is released by the partition that created it.");
    }

    /// <summary>Maps pool keys to partitions and answers the questions that span every partition.</summary>
    internal sealed class PartitionRegistry
    {
        private const string InconsistentMaxPoolSizeMessage = "Multiple pools have different Max Pool Size values";
        private const string InconsistentTimeoutMessage = "Multiple pools have different Timeout values";
        private readonly IConnectionPoolConfigParser _configParser;
        private readonly ConcurrentDictionary<PoolKey, SnowflakeDbConnectionPool> _partitions = new();
        private readonly Func<PoolKey, ConnectionPoolConfig, ISessionSource> _sourceFactory;
        private readonly LockObject _createLock = new();

        /// <summary>
        /// Creates an empty registry that reads the settings of a new partition with <paramref name="configParser"/>.
        /// Its partitions get their sessions from <see cref="DefaultSourceFactory"/>.
        /// </summary>
        /// <exception cref="ArgumentNullException">Thrown when <paramref name="configParser"/> is null.</exception>
        internal PartitionRegistry(IConnectionPoolConfigParser configParser)
            : this(configParser, DefaultSourceFactory)
        {
        }

        /// <summary>
        /// Creates an empty registry that reads the settings of a new partition with <paramref name="configParser"/>.
        /// Its partitions get their sessions from the source that <paramref name="sourceFactory"/> returns.
        /// </summary>
        /// <remarks>
        /// <paramref name="sourceFactory"/> runs once for each partition the registry keeps, under a lock that every
        /// partition creation in this registry shares, so it does not call the driver. It returns a new source on every
        /// call, because a source serves exactly one partition.
        /// </remarks>
        /// <exception cref="ArgumentNullException">Thrown when <paramref name="configParser"/> or <paramref name="sourceFactory"/> is null.</exception>
        internal PartitionRegistry(
            IConnectionPoolConfigParser configParser,
            Func<PoolKey, ConnectionPoolConfig, ISessionSource> sourceFactory)
        {
            ArgumentNullExceptionHelper.ThrowIfNull(configParser, nameof(configParser));
            ArgumentNullExceptionHelper.ThrowIfNull(sourceFactory, nameof(sourceFactory));
            _configParser = configParser;
            _sourceFactory = sourceFactory;
        }

        /// <summary>
        /// Builds a source that reuses sessions when pooling is enabled and opens a new session on every acquire
        /// otherwise.
        /// </summary>
        internal static Func<PoolKey, ConnectionPoolConfig, ISessionSource> DefaultSourceFactory { get; } =
            static (_, config) => config.PoolingEnabled
                ? new ReusingSessionSource(config)
                : new NoReuseSessionSource(config);

        /// <summary>Returns the number of keys in this registry.</summary>
        internal int RegisteredKeyCount => _partitions.Count;

        /// <summary>
        /// Returns the partition for <paramref name="key"/>.
        /// The connection string is parsed only when the key is new, and a failed parse registers nothing.
        /// Concurrent first lookups of one key may each parse; one partition is created and kept.
        /// </summary>
        /// <exception cref="SnowflakeDriverException">
        /// A pool setting in the connection string is invalid, or the connection string cannot be parsed.
        /// </exception>
        internal SnowflakeDbConnectionPool GetOrCreate(PoolKey key) =>
            GetOrCreate(key, () => _configParser.Parse(key.ConnectionString));

        /// <summary>
        /// Returns the partition for <paramref name="key"/>. The pool settings are read from
        /// <paramref name="parameters"/> only when the key is new, and a failed read registers nothing.
        /// </summary>
        /// <exception cref="SnowflakeDriverException">A pool setting in <paramref name="parameters"/> is invalid.</exception>
        internal SnowflakeDbConnectionPool GetOrCreate(PoolKey key, IReadOnlyDsnParamStore parameters) =>
            GetOrCreate(key, () => _configParser.Parse(parameters));

        /// <summary>
        /// Returns the partition for <paramref name="key"/>. A key that is already registered keeps
        /// its partition; <paramref name="config"/> applies only when the key is new.
        /// </summary>
        /// <exception cref="ArgumentNullException">Thrown when <paramref name="config"/> is null.</exception>
        internal SnowflakeDbConnectionPool GetOrCreate(PoolKey key, ConnectionPoolConfig config)
        {
            ArgumentNullExceptionHelper.ThrowIfNull(config, nameof(config));
            return GetOrCreate(key, () => config);
        }

        /// <summary>
        /// Returns the partition for <paramref name="key"/>.
        /// <paramref name="configFactory"/> runs only when the key is new, without holding a lock. Concurrent first lookups
        /// of one key may each run it, and the source factory then runs once for the partition that is kept. A factory that
        /// throws registers nothing, and the next lookup runs the factories again.
        /// </summary>
        internal SnowflakeDbConnectionPool GetOrCreate(PoolKey key, Func<ConnectionPoolConfig> configFactory)
        {
            ArgumentNullExceptionHelper.ThrowIfNull(configFactory, nameof(configFactory));
            if (_partitions.TryGetValue(key, out var partition))
                return partition;

            var config = configFactory();
            lock (_createLock)
            {
                if (_partitions.TryGetValue(key, out partition))
                    return partition;

                partition = new SnowflakeDbConnectionPool(key, config, _sourceFactory(key, config));
                _partitions[key] = partition;
                return partition;
            }
        }

        /// <summary>Returns the number of sessions across the partitions in this registry.</summary>
        internal int CurrentPoolSize() => _partitions.Values.Sum(partition => partition.CurrentPoolSize);

        /// <summary>
        /// Returns the shared maximum pool size, or the default when this registry is empty.
        /// </summary>
        /// <exception cref="SnowflakeDriverException">Partitions report different maximum sizes.</exception>
        internal int UniformMaxPoolSize()
        {
            var sizes = _partitions.Values.Select(partition => partition.MaxPoolSize).Distinct().ToArray();
            return sizes.Length switch
            {
                0 => _configParser.Config.MaxPoolSize,
                1 => sizes[0],
                _ => throw new SnowflakeDriverException(
                    SFError.INCONSISTENT_RESULT_ERROR,
                    null,
                    InconsistentMaxPoolSizeMessage),
            };
        }

        /// <summary>
        /// Returns the shared expiration timeout in whole seconds, or the default when this registry is empty.
        /// </summary>
        /// <exception cref="SnowflakeDriverException">Partitions report different expiration timeouts.</exception>
        internal long UniformTimeoutSeconds()
        {
            var timeouts = _partitions.Values
                .Select(partition => PoolTimeout.ToWholeSeconds(partition.ExpirationTimeout, mapInfiniteToMinusOne: true))
                .Distinct()
                .ToArray();
            return timeouts.Length switch
            {
                0 => PoolTimeout.ToWholeSeconds(_configParser.Config.ExpirationTimeout, mapInfiniteToMinusOne: true),
                1 => timeouts[0],
                _ => throw new SnowflakeDriverException(
                    SFError.INCONSISTENT_RESULT_ERROR,
                    null,
                    InconsistentTimeoutMessage),
            };
        }

        /// <summary>
        /// Removes every partition and then retires each one, which closes its idle sessions and keeps no session that
        /// is released later. A lookup that runs concurrently registers a new partition.
        /// </summary>
        internal void ClearAll()
        {
            var removed = new List<SnowflakeDbConnectionPool>();
            foreach (var key in _partitions.Keys)
            {
                if (_partitions.TryRemove(key, out var partition))
                    removed.Add(partition);
            }

            foreach (var partition in removed)
                partition.Retire();
        }
    }
}
