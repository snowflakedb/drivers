using System.Data;
using System.Data.Common;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Security;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Compatibility;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Client;

public partial class SnowflakeDbConnection : DbConnection, ISnowflakeDbConnection, IConnectionHandleWrapper
{
    private const string UnableToCloseMessage = "Unable to close connection.";
    private const string ClosingCancelledMessage = "Closing the connection was cancelled.";
    private const string ChangeDatabaseCancelledMessage = "Changing the database was cancelled.";
    private const int DefaultConnectionTimeoutSeconds = 300;

    /// <summary>The discard of a session whose open finished after the connection closed is not tied to the open's token.</summary>
    private static readonly CancellationToken LateOpenDiscardToken = default;

    private readonly IDatabaseDriverService _driver;
    private readonly ILogger<SnowflakeDbConnection> _logger;
    private readonly IDsnHandler _dsnHandler;
    private readonly SnowflakeDbConnectionPool.PartitionRegistry _registry;
    private string _connectionString = string.Empty;
    private readonly LockObject _sessionLock = new();
    private ConnectionState _state = ConnectionState.Closed;
    private PooledSession? _session;
    private CloseAttempt? _closeAttempt;
    private int _openAttempt;
    private readonly TransactionFactory _transactionFactory;
    private readonly LockObject _transactionLock = new();
    private SnowflakeDbTransaction? _activeTransaction;
    private int _connectionTimeout = DefaultConnectionTimeoutSeconds;
    private bool _honorSessionTimezone;
    private volatile bool _numberOverflowAsString;

    public SnowflakeDbConnection()
        : this(string.Empty)
    {
    }

    public SnowflakeDbConnection(string connectionString)
        : this(new DatabaseDriverServiceClient(SfCoreTransport.Instance), connectionString, SnowflakeDbConnectionPool.Default)
    {
    }

    internal SnowflakeDbConnection(
        IDatabaseDriverService driver,
        string connectionString,
        SnowflakeDbConnectionPool.PartitionRegistry registry)
        : this(driver, connectionString, registry, LoggerProvider.GetLogger<SnowflakeDbConnection>())
    {
    }

    internal SnowflakeDbConnection(
        IDatabaseDriverService driver,
        string connectionString,
        SnowflakeDbConnectionPool.PartitionRegistry registry,
        ILogger<SnowflakeDbConnection> logger)
        : this(driver, connectionString, DsnHandler.Instance, registry, logger)
    {
    }

    internal SnowflakeDbConnection(
        IDatabaseDriverService driver,
        string connectionString,
        IDsnHandler dsnHandler,
        SnowflakeDbConnectionPool.PartitionRegistry registry,
        ILogger<SnowflakeDbConnection> logger)
        : this(driver, connectionString, dsnHandler, registry, logger, null)
    {
    }

    /// <summary>
    /// Creates a connection that loads its connection string with <paramref name="dsnHandler"/>, acquires sessions
    /// from <paramref name="registry"/>, and begins transactions with <paramref name="transactionFactory"/>, or with
    /// the sf_core transaction when it is null.
    /// </summary>
    /// <exception cref="ArgumentNullException">
    /// Thrown when <paramref name="driver"/>, <paramref name="dsnHandler"/>, <paramref name="registry"/>, or
    /// <paramref name="logger"/> is null.
    /// </exception>
    internal SnowflakeDbConnection(
        IDatabaseDriverService driver,
        string connectionString,
        IDsnHandler dsnHandler,
        SnowflakeDbConnectionPool.PartitionRegistry registry,
        ILogger<SnowflakeDbConnection> logger,
        TransactionFactory? transactionFactory)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(driver, nameof(driver));
        ArgumentNullExceptionHelper.ThrowIfNull(dsnHandler, nameof(dsnHandler));
        ArgumentNullExceptionHelper.ThrowIfNull(registry, nameof(registry));
        ArgumentNullExceptionHelper.ThrowIfNull(logger, nameof(logger));
        _driver = driver;
        _connectionString = connectionString ?? string.Empty;
        _dsnHandler = dsnHandler;
        _registry = registry;
        _logger = logger;
        _transactionFactory = transactionFactory ?? ((connection, isolationLevel) => new SnowflakeTransaction(connection, () => new SnowflakeStatement(connection), _driver, LoggerProvider.GetLogger<SnowflakeTransaction>(), isolationLevel));
    }

    internal delegate ISnowflakeTransaction TransactionFactory(SnowflakeDbConnection connection, IsolationLevel isolationLevel);

    [AllowNull]
    public override string ConnectionString
    {
        get => _connectionString;
        set => _connectionString = value ?? string.Empty;
    }

    /// <summary>The current database of the session while the connection is open and no close is in progress; otherwise an empty string.</summary>
    /// <exception cref="SnowflakeDbException">sf_core could not report the session of the open connection.</exception>
    public override string Database => ReadSessionInfo(info => info.HasDatabase ? info.Database : string.Empty);

    public override string DataSource => string.Empty;

    /// <summary>The Snowflake server version while the connection is open and no close is in progress; otherwise an empty string.</summary>
    /// <exception cref="SnowflakeDbException">sf_core could not report the server version of the open connection.</exception>
    public override string ServerVersion =>
        OpenPooledSession is { } session
            ? CallDriver(session, () => _driver.ConnectionGetServerVersion(new ConnectionGetServerVersionRequest { ConnHandle = session.ConnHandle })).ServerVersion
            : string.Empty;

    public override ConnectionState State => _state;

    /// <summary>The Snowflake session id while the connection is open and no close is in progress; otherwise an empty string.</summary>
    /// <exception cref="SnowflakeDbException">sf_core could not report the session of the open connection.</exception>
    public string SessionId =>
        ReadSessionInfo(info => info.HasSessionId ? info.SessionId.ToString(CultureInfo.InvariantCulture) : string.Empty);

    // TODO Open() and OpenAsync() do not read these properties; the connection string is the only source of connection options.
    public SecureString Password { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Passcode { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString OAuthClientSecret { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Token { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    ConnectionHandle? IConnectionHandleWrapper.ConnHandle => OpenPooledSession?.ConnHandle;

    bool IConnectionHandleWrapper.HonorSessionTimezone => _honorSessionTimezone;

    bool IConnectionHandleWrapper.NumberOverflowAsString => _numberOverflowAsString;

    /// <summary>Gets the login timeout in seconds; 0 when the login has no time limit.</summary>
    /// <remarks>
    /// Before the connection opens, the value is the default of 300 seconds, whatever the connection string says.
    /// After it opens, the value is the timeout the connection string resolved to, which the login timeout and the
    /// connection and retry timeouts decide.
    /// </remarks>
    public override int ConnectionTimeout => _connectionTimeout;

    /// <summary>The session checked out by <see cref="Open"/>, or null when the connection is closed.</summary>
    internal PooledSession? Session => _session;

    protected override DbProviderFactory DbProviderFactory => new SnowflakeDbFactory();

    /// <summary>
    /// The session that this class and <see cref="IConnectionHandleWrapper.ConnHandle"/> pass to sf_core, or null unless the
    /// connection is open and no release or discard of its session is running or has finished, so the metadata members,
    /// <see cref="ChangeDatabase"/>, commands, and transactions treat the connection as closed at the same moments.
    /// </summary>
    private PooledSession? OpenPooledSession
    {
        get
        {
            lock (_sessionLock)
                return _state == ConnectionState.Open && _session is { IsCheckedOut: true } session ? session : null;
        }
    }

    /// <summary>
    /// Switches the open session to <paramref name="databaseName"/>, which Snowflake resolves as an identifier: an unquoted
    /// name matches case-insensitively and a name in double quotes matches exactly.
    /// </summary>
    /// <exception cref="SnowflakeConnectionException">
    /// The connection is not open, or a close is in progress (<see cref="SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION"/>).
    /// </exception>
    /// <exception cref="SnowflakeDbException">Snowflake rejected the name, or the database could not be switched.</exception>
    public override void ChangeDatabase(string databaseName)
    {
        var session = OpenSession();
        var request = UseDatabaseRequest(session, databaseName);
        _ = CallDriver(session, () => _driver.ConnectionUseDatabase(request));
    }

    // TODO this implementation is just PoC and will undergo heavy refactoring.
    /// <summary>Opens the connection with the settings of <see cref="ConnectionString"/>.</summary>
    /// <exception cref="SnowflakeConnectionException">
    /// The connection is already open (<see cref="SFError.CONNECTION_ALREADY_OPEN"/>), it is
    /// <see cref="ConnectionState.Broken"/> because closing it failed (<see cref="SFError.CONNECTION_BROKEN"/>), it was
    /// closed, disposed, or opened again before this open finished (<see cref="SFError.CONNECTION_CLOSED_WHILE_OPENING"/>,
    /// after the session this open acquired is discarded), or it could not be opened.
    /// </exception>
    /// <exception cref="SnowflakeAuthenticationException">Snowflake rejected the credentials.</exception>
    /// <exception cref="SnowflakeConfigurationException">The connection string is malformed or a setting is missing or invalid.</exception>
    public override void Open()
    {
        ThrowIfOpen();

        if (_state == ConnectionState.Broken)
            throw PublicExceptionFactory.Create(SFError.CONNECTION_BROKEN);

        var attempt = BeginOpen();
        SessionOptions? options = null;
        PooledSession session;
        OpenSettings settings;
        try
        {
            options = SessionOptions.Load(_dsnHandler, _connectionString, _logger);
            settings = ReadOpenSettings(options);
            session = Partition(options).Acquire(_driver, options);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception, options, attempt);
        }

        if (TryPublish(attempt, session, settings))
            return;

        session.Partition.Discard(session);
        throw ClosedWhileOpening();
    }

    /// <summary>
    /// Opens the connection with the settings of <see cref="ConnectionString"/>; returns without doing anything when the
    /// connection is already open or is <see cref="ConnectionState.Broken"/>.
    /// </summary>
    /// <exception cref="SnowflakeConnectionException">
    /// The connection was closed, disposed, or opened again before this open finished
    /// (<see cref="SFError.CONNECTION_CLOSED_WHILE_OPENING"/>, after the session this open acquired is discarded), or it
    /// could not be opened.
    /// </exception>
    /// <exception cref="SnowflakeAuthenticationException">Snowflake rejected the credentials.</exception>
    /// <exception cref="SnowflakeConfigurationException">The connection string is malformed or a setting is missing or invalid.</exception>
    /// <exception cref="TaskCanceledException"><paramref name="cancellationToken"/> was cancelled before the connection opened.</exception>
    public override async Task OpenAsync(CancellationToken cancellationToken)
    {
        if (_state is ConnectionState.Open or ConnectionState.Broken)
            return;

        var attempt = BeginOpen();
        SessionOptions? options = null;
        PooledSession session;
        OpenSettings settings;
        try
        {
            options = SessionOptions.Load(_dsnHandler, _connectionString, _logger);
            settings = ReadOpenSettings(options);
            session = await Partition(options).AcquireAsync(_driver, options, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception) when (IsCancellation(exception, cancellationToken))
        {
            throw CancelOpen(exception, attempt);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception, options, attempt);
        }

        if (TryPublish(attempt, session, settings))
            return;

        await session.Partition.DiscardAsync(session, LateOpenDiscardToken).ConfigureAwait(false);
        throw ClosedWhileOpening();
    }

    /// <summary>Closes the connection and releases its session through the partition that created it.</summary>
    /// <remarks>
    /// An active transaction is rolled back first. When that rollback fails, the failure is logged and the session is
    /// excluded from pooling.
    /// </remarks>
    /// <exception cref="SnowflakeDbException">
    /// Closing the session failed. When its sf_core connection could not be closed, the connection is
    /// <see cref="ConnectionState.Broken"/> with its session and a later call retries; when only a handle release failed
    /// afterward, the connection is closed.
    /// </exception>
    /// <exception cref="SnowflakeConnectionException">
    /// Another call is already closing this connection (<see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/>). That call
    /// decides whether the connection ends closed or <see cref="ConnectionState.Broken"/>.
    /// </exception>
    public override void Close()
    {
        if (_state == ConnectionState.Closed)
        {
            return;
        }

        if (TakeActiveTransaction()?.EndOnConnectionClose() == true)
            ExcludeSessionFromPooling();

        ReleaseSession();
    }

    public bool IsOpen() => _state == ConnectionState.Open;

    /// <summary>Excludes this connection's session from pooling when the connection closes.</summary>
    /// <exception cref="Exception">Thrown when no session has been created for this connection.</exception>
    public void PreventPooling()
    {
        if (_session is null)
        {
            throw new Exception(
                "Session not yet created for this connection. Unable to prevent the session from pooling");
        }

        _session.PreventPooling = true;
    }

    /// <summary>Closes the connection as <see cref="Close"/> does, without blocking on the session's close.</summary>
    /// <remarks>
    /// The rollback of an active transaction and the logout honor <paramref name="cancellationToken"/>. A logout that fails
    /// or is cancelled leaves the connection <see cref="ConnectionState.Broken"/> with its session, and a later call retries.
    /// Once the logout has succeeded, the session's handles are released and the connection is closed whatever the token.
    /// </remarks>
    /// <exception cref="SnowflakeDbException">
    /// Closing the session failed. When its sf_core connection could not be closed, the connection is
    /// <see cref="ConnectionState.Broken"/> with its session; when only a handle release failed afterward, the connection is
    /// closed.
    /// </exception>
    /// <exception cref="SnowflakeConnectionException">
    /// Another call is already closing this connection (<see cref="SFError.CONNECTION_CLOSE_IN_PROGRESS"/>).
    /// </exception>
    /// <exception cref="OperationCanceledException"><paramref name="cancellationToken"/> was cancelled.</exception>
    public async Task CloseAsync(CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
            await Task.FromCanceled(cancellationToken).ConfigureAwait(false);

        if (_state == ConnectionState.Closed)
            return;

        var transaction = TakeActiveTransaction();
        if (transaction is not null && await transaction.EndOnConnectionCloseAsync(cancellationToken).ConfigureAwait(false))
            ExcludeSessionFromPooling();

        await ReleaseSessionAsync(cancellationToken).ConfigureAwait(false);
    }

    public bool IsStillRunning(QueryStatus status) => status.IsStillRunning();

    public bool IsAnError(QueryStatus status) => status.IsAnError();

    internal bool HasActiveExplicitTransaction()
    {
        lock (_transactionLock)
            return _activeTransaction?.IsOpen == true;
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            try
            {
                Close();
            }
            catch (Exception exception)
            {
                _logger.LogWarning(exception, UnableToCloseMessage);
            }

            DiscardSession();
        }
        else
        {
            DiscardSessionInBackground();
        }

        base.Dispose(disposing);
    }

    protected override DbTransaction BeginDbTransaction(IsolationLevel isolationLevel) => SyncOverAsync.Wait(token => BeginDbTransactionAsync(isolationLevel, false, token).AsTask());

#if NETFRAMEWORK
    protected ValueTask<DbTransaction> BeginDbTransactionAsync(IsolationLevel isolationLevel, CancellationToken cancellationToken) =>
        BeginDbTransactionAsync(isolationLevel, true, cancellationToken);
#else
    protected override ValueTask<DbTransaction> BeginDbTransactionAsync(IsolationLevel isolationLevel, CancellationToken cancellationToken) =>
        BeginDbTransactionAsync(isolationLevel, true, cancellationToken);
#endif

    protected override DbCommand CreateDbCommand() =>
        new SnowflakeDbCommand { Connection = this };

    private async ValueTask<DbTransaction> BeginDbTransactionAsync(IsolationLevel isolationLevel, bool isAsync, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        SnowflakeDbTransaction transaction;
        lock (_transactionLock)
        {
            if (_activeTransaction?.IsOpen == true)
                throw PublicExceptionFactory.Create(SFError.TRANSACTION_ALREADY_ACTIVE);

            transaction = new SnowflakeDbTransaction(this, _session, _transactionFactory(this, isolationLevel));
            _activeTransaction = transaction;
        }

        try
        {
            if (isAsync)
                await transaction.BeginAsync(cancellationToken).ConfigureAwait(false);
            else
                transaction.Begin();
        }
        catch
        {
            lock (_transactionLock)
            {
                if (ReferenceEquals(_activeTransaction, transaction))
                    _activeTransaction = null;
            }

            throw;
        }

        return transaction;
    }

    private static bool IsCancellation(Exception exception, CancellationToken cancellationToken) => exception switch
    {
        OperationCanceledException => true,
        ServiceException service => service.Error.Kind == ErrorKind.Cancelled,
        TransportException => cancellationToken.IsCancellationRequested,
        _ => false,
    };

    private void ThrowIfOpen()
    {
        if (_state == ConnectionState.Open)
            throw PublicExceptionFactory.Create(SFError.CONNECTION_ALREADY_OPEN);
    }

    // A failure that is not a driver error, such as a malformed sf_core response, is kept as the cause
    // of an INTERNAL_ERROR, as the old driver keeps it. The options are null when they could not be resolved.
    private static SnowflakeException ToCarrier(Exception exception, SessionOptions? options) => exception switch
    {
        SnowflakeException carrier => carrier,
        ServiceException { Error.Kind: not ErrorKind.Cancelled } service => ConnectionErrorMapper.FromCore(
            service,
            options is null ? null : AuthenticationTimeoutSeconds(options)),
        ServiceException service => SnowflakeException.FromCore(service),
        TransportException transport => SnowflakeException.FromCore(transport),
        _ => new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, exception, exception.Message),
    };

    // Built in the catch block rather than an exception filter: an exception thrown inside a filter
    // is swallowed, which would let the internal carrier escape to the caller.
    private SnowflakeDbException FailOpen(Exception exception, SessionOptions? options, int attempt)
    {
        var carrier = ToCarrier(exception, options);
        _logger.OpenFailed(carrier);
        AbandonFailedOpen(attempt);
        return PublicExceptionFactory.CreateForFailedOpen(carrier);
    }

    private static SnowflakeDbException ClosedWhileOpening() =>
        PublicExceptionFactory.CreateForFailedOpen(new SnowflakeDriverException(SFError.CONNECTION_CLOSED_WHILE_OPENING, null));

    // A ServiceException is not kept as the cause, for the reason given on SnowflakeException.FromCore.
    private TaskCanceledException CancelOpen(Exception cause, int attempt)
    {
        AbandonFailedOpen(attempt);
        return new TaskCanceledException("Connecting was cancelled", cause is ServiceException ? null : cause);
    }

    private void AbandonFailedOpen(int attempt)
    {
        lock (_sessionLock)
        {
            if (attempt != _openAttempt)
                return;

            lock (_transactionLock)
            {
                _activeTransaction?.Abandon();
                _activeTransaction = null;
            }

            _state = ConnectionState.Closed;
        }
    }

    private int BeginOpen()
    {
        lock (_sessionLock)
        {
            _state = ConnectionState.Connecting;
            return ++_openAttempt;
        }
    }

    private bool TryPublish(int attempt, PooledSession session, OpenSettings settings)
    {
        lock (_sessionLock)
        {
            if (attempt != _openAttempt)
                return false;

            _session = session;
            _connectionTimeout = settings.ConnectionTimeout;
            _honorSessionTimezone = settings.HonorSessionTimezone;
            _numberOverflowAsString = settings.NumberOverflowAsString;
            _state = ConnectionState.Open;
            return true;
        }
    }

    /// <summary>
    /// Detaches the session from this connection. Returns null when a close of that session is running: the close owns the
    /// session and discards it itself when it fails, because a session that a close released may already belong to
    /// another connection.
    /// </summary>
    private PooledSession? TakeSession()
    {
        lock (_sessionLock)
        {
            var session = _session;
            _session = null;
            _state = ConnectionState.Closed;
            _openAttempt++;
            if (_closeAttempt is { } closing && ReferenceEquals(closing.Session, session))
            {
                closing.DiscardRequested = true;
                return null;
            }

            return session;
        }
    }

    private static OpenSettings ReadOpenSettings(SessionOptions options) => new(
        ConnectionTimeoutSeconds(options),
        options.Parameters.Read(DsnParamsRegistry.HonorSessionTimezone),
        options.Parameters.Read(DsnParamsRegistry.AllowNumberOverflowAsString));

    private static int ConnectionTimeoutSeconds(SessionOptions options) =>
        options.CoreOptions
            .Where(option => string.Equals(option.Key, "login_timeout", StringComparison.OrdinalIgnoreCase))
            .Select(option => int.TryParse(option.Value.StringValue, NumberStyles.Integer, CultureInfo.InvariantCulture, out var seconds) ? seconds : DefaultConnectionTimeoutSeconds)
            .DefaultIfEmpty(DefaultConnectionTimeoutSeconds)
            .First();

    private static string? AuthenticationTimeoutSeconds(SessionOptions options) =>
        options.CoreOptions
            .Where(option => string.Equals(option.Key, "authentication_timeout", StringComparison.OrdinalIgnoreCase))
            .Select(option => option.Value.StringValue)
            .FirstOrDefault();

    private string ReadSessionInfo(Func<ConnectionGetInfoResponse, string> select) =>
        OpenPooledSession is { } session
            ? select(CallDriver(session, () => _driver.ConnectionGetInfo(SessionOpener.InfoRequest(session.ConnHandle))))
            : string.Empty;

    /// <exception cref="SnowflakeConnectionException">The connection is not open, or a close is in progress.</exception>
    private PooledSession OpenSession() =>
        OpenPooledSession ?? throw PublicExceptionFactory.Create(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION);

    private static ConnectionUseDatabaseRequest UseDatabaseRequest(PooledSession session, string databaseName) =>
        new() { ConnHandle = session.ConnHandle, Database = databaseName ?? string.Empty };

    /// <summary>Switches the open session to <paramref name="databaseName"/> as <see cref="ChangeDatabase"/> does, without blocking.</summary>
    /// <remarks>
    /// The public <c>ChangeDatabaseAsync</c> override delegates here. <see cref="DbConnection"/> does not declare that
    /// method on .NET Framework, so the override exists only on .NET.
    /// </remarks>
    /// <exception cref="SnowflakeConnectionException">The connection is not open, or a close is in progress.</exception>
    /// <exception cref="SnowflakeDbException">Snowflake rejected the name, or the database could not be switched.</exception>
    /// <exception cref="OperationCanceledException"><paramref name="cancellationToken"/> was cancelled.</exception>
    private async Task ChangeDatabaseCoreAsync(string databaseName, CancellationToken cancellationToken)
    {
        var session = OpenSession();
        var request = UseDatabaseRequest(session, databaseName);
        try
        {
            await _driver.ConnectionUseDatabaseAsync(request, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception) when (IsCancellation(exception, cancellationToken))
        {
            throw new OperationCanceledException(ChangeDatabaseCancelledMessage, exception is ServiceException ? null : exception, cancellationToken);
        }
        catch (Exception exception)
        {
            throw ToPublicException(session, exception);
        }
    }

    private static T CallDriver<T>(PooledSession session, Func<T> call)
    {
        try
        {
            return call();
        }
        catch (Exception exception)
        {
            throw ToPublicException(session, exception);
        }
    }

    private static SnowflakeDbException ToPublicException(PooledSession session, Exception exception)
    {
        var carrier = SnowflakeException.ToCarrier(exception);
        session.OnOperationFailed(carrier);
        return PublicExceptionFactory.Create(carrier);
    }

    private void DiscardSession()
    {
        var session = TakeSession();
        session?.Partition.Discard(session);
    }

    private void DiscardSessionInBackground()
    {
        if (Environment.HasShutdownStarted || AppDomain.CurrentDomain.IsFinalizingForUnload())
            return;

        var session = TakeSession();
        if (session is null)
            return;

        var logger = _logger;
        _ = Task.Run(() => DiscardSessionInBackgroundAsync(session, logger, SessionOpener.CleanupToken));
    }

    private static async Task DiscardSessionInBackgroundAsync(
        PooledSession session,
        ILogger logger,
        CancellationToken cancellationToken)
    {
        try
        {
            await session.Partition.DiscardAsync(session, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception)
        {
            logger.LogWarning(exception, UnableToCloseMessage);
        }
    }

    /// <exception cref="SnowflakeDriverException">A pool setting in the connection string is invalid.</exception>
    private SnowflakeDbConnectionPool Partition(SessionOptions options) =>
        _registry.GetOrCreate(PoolKeyFactory.From(_connectionString), options.Parameters);

    private static string SecretSetterNotSupported([CallerMemberName] string? propertyName = null) =>
        $"Setting {propertyName} is not supported yet; supply it in the connection string.";

    private SnowflakeDbTransaction? TakeActiveTransaction()
    {
        lock (_transactionLock)
        {
            var transaction = _activeTransaction;
            _activeTransaction = null;
            return transaction;
        }
    }

    private void ReleaseSession()
    {
        var closing = BeginClose();
        if (closing is not null)
        {
            try
            {
                closing.Session.Partition.Release(closing.Session);
            }
            catch (Exception exception)
            {
                var discard = EndClose(closing, broken: !closing.Session.IsReleased);
                discard?.Partition.Discard(discard);
                throw PublicExceptionFactory.Create(SnowflakeException.ToCarrier(exception));
            }
        }

        EndClose(closing, broken: false);
    }

    private async Task ReleaseSessionAsync(CancellationToken cancellationToken)
    {
        var closing = BeginClose();
        if (closing is not null)
        {
            try
            {
                await closing.Session.Partition.ReleaseAsync(closing.Session, cancellationToken).ConfigureAwait(false);
            }
            catch (Exception exception) when (IsCancellation(exception, cancellationToken))
            {
                await DiscardIfRequestedAsync(EndClose(closing, broken: !closing.Session.IsReleased), SessionOpener.CleanupToken).ConfigureAwait(false);
                throw new OperationCanceledException(ClosingCancelledMessage, exception is ServiceException ? null : exception, cancellationToken);
            }
            catch (Exception exception)
            {
                await DiscardIfRequestedAsync(EndClose(closing, broken: !closing.Session.IsReleased), SessionOpener.CleanupToken).ConfigureAwait(false);
                throw PublicExceptionFactory.Create(SnowflakeException.ToCarrier(exception));
            }
        }

        EndClose(closing, broken: false);
    }

    private static Task DiscardIfRequestedAsync(PooledSession? session, CancellationToken cancellationToken) =>
        session is null ? Task.CompletedTask : session.Partition.DiscardAsync(session, cancellationToken);

    /// <summary>Marks the close of the current session as running. Returns null when the connection has no session.</summary>
    /// <exception cref="SnowflakeConnectionException">A close of the current session is already running.</exception>
    private CloseAttempt? BeginClose()
    {
        lock (_sessionLock)
        {
            if (_closeAttempt is { } running && ReferenceEquals(running.Session, _session))
                throw PublicExceptionFactory.Create(SFError.CONNECTION_CLOSE_IN_PROGRESS);

            _openAttempt++;
            return _session is null ? null : _closeAttempt = new CloseAttempt(_session);
        }
    }

    /// <summary>
    /// Ends <paramref name="closing"/>. Returns the session that a <see cref="Dispose(bool)"/> detached while the close ran
    /// and that the failed close did not release, which the caller then discards; otherwise returns null.
    /// </summary>
    private PooledSession? EndClose(CloseAttempt? closing, bool broken)
    {
        lock (_sessionLock)
        {
            if (closing is not null && ReferenceEquals(_closeAttempt, closing))
                _closeAttempt = null;

            var session = closing?.Session;
            if (!ReferenceEquals(_session, session))
                return broken && closing?.DiscardRequested == true ? session : null;

            if (broken)
            {
                _state = ConnectionState.Broken;
                return null;
            }

            _session = null;
            _state = ConnectionState.Closed;
            return null;
        }
    }

    private void ExcludeSessionFromPooling()
    {
        if (_session is { } session)
            session.PreventPooling = true;
    }

    private readonly record struct OpenSettings(int ConnectionTimeout, bool HonorSessionTimezone, bool NumberOverflowAsString);

    private sealed class CloseAttempt
    {
        internal CloseAttempt(PooledSession session) => Session = session;

        internal PooledSession Session { get; }

        internal bool DiscardRequested { get; set; }
    }
}
