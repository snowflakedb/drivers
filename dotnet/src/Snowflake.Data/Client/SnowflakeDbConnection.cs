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

public class SnowflakeDbConnection : DbConnection, ISnowflakeDbConnection, IConnectionHandleWrapper
{
    private const string UnableToCloseMessage = "Unable to close connection.";
    private const int DefaultConnectionTimeoutSeconds = 300;

    private readonly IDatabaseDriverService _driver;
    private readonly ILogger<SnowflakeDbConnection> _logger;
    private readonly IDsnHandler _dsnHandler;
    private readonly SnowflakeDbConnectionPool.PartitionRegistry _registry;
    private string _connectionString = string.Empty;
    private ConnectionState _state = ConnectionState.Closed;
    private PooledSession? _session;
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

    public override string Database => string.Empty;

    public override string DataSource => string.Empty;

    public override string ServerVersion => string.Empty;

    public override ConnectionState State => _state;

    public string SessionId => throw new NotImplementedException("TODO SNOW-4382580");

    // TODO Open() and OpenAsync() do not read these properties; the connection string is the only source of connection options.
    public SecureString Password { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Passcode { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString OAuthClientSecret { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Token { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    ConnectionHandle? IConnectionHandleWrapper.ConnHandle => _session?.ConnHandle;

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

    public override void ChangeDatabase(string databaseName) =>
        throw new NotSupportedException();

    // TODO this implementation is just PoC and will undergo heavy refactoring.
    /// <summary>Opens the connection with the settings of <see cref="ConnectionString"/>.</summary>
    /// <exception cref="SnowflakeConnectionException">
    /// The connection is already open (<see cref="SFError.CONNECTION_ALREADY_OPEN"/>), or it could not be opened.
    /// </exception>
    /// <exception cref="SnowflakeAuthenticationException">Snowflake rejected the credentials.</exception>
    /// <exception cref="SnowflakeConfigurationException">The connection string is malformed or a setting is missing or invalid.</exception>
    public override void Open()
    {
        ThrowIfOpen();
        _state = ConnectionState.Connecting;
        SessionOptions? options = null;
        try
        {
            options = SessionOptions.Load(_dsnHandler, _connectionString, _logger);
            _honorSessionTimezone = options.Parameters.Read(DsnParamsRegistry.HonorSessionTimezone);
            _numberOverflowAsString = options.Parameters.Read(DsnParamsRegistry.AllowNumberOverflowAsString);
            _session = Partition(options).Acquire(_driver, options);
            _connectionTimeout = ConnectionTimeoutSeconds(options);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception, options);
        }

        _state = ConnectionState.Open;
    }

    /// <summary>Opens the connection with the settings of <see cref="ConnectionString"/>; returns without doing anything when the connection is already open.</summary>
    /// <exception cref="SnowflakeConnectionException">The connection could not be opened.</exception>
    /// <exception cref="SnowflakeAuthenticationException">Snowflake rejected the credentials.</exception>
    /// <exception cref="SnowflakeConfigurationException">The connection string is malformed or a setting is missing or invalid.</exception>
    /// <exception cref="TaskCanceledException"><paramref name="cancellationToken"/> was cancelled before the connection opened.</exception>
    public override async Task OpenAsync(CancellationToken cancellationToken)
    {
        if (_state == ConnectionState.Open)
            return;

        _state = ConnectionState.Connecting;
        SessionOptions? options = null;
        try
        {
            options = SessionOptions.Load(_dsnHandler, _connectionString, _logger);
            _honorSessionTimezone = options.Parameters.Read(DsnParamsRegistry.HonorSessionTimezone);
            _numberOverflowAsString = options.Parameters.Read(DsnParamsRegistry.AllowNumberOverflowAsString);
            _session = await Partition(options).AcquireAsync(_driver, options, cancellationToken).ConfigureAwait(false);
            _connectionTimeout = ConnectionTimeoutSeconds(options);
        }
        catch (Exception exception) when (IsCancellation(exception, cancellationToken))
        {
            throw CancelOpen(exception);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception, options);
        }

        _state = ConnectionState.Open;
    }

    /// <summary>Closes the connection and releases its session through the partition that created it.</summary>
    /// <remarks>
    /// An active transaction is rolled back first. When that rollback fails, the failure is logged and the session is
    /// excluded from pooling.
    /// </remarks>
    /// <exception cref="SnowflakeDbException">
    /// Closing the session failed. The connection is closed anyway, after every release of the session's handles has run.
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

    public async Task CloseAsync(CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
            await Task.FromCanceled(cancellationToken).ConfigureAwait(false);

        if (_state == ConnectionState.Closed)
            return;

        var transaction = TakeActiveTransaction();
        if (transaction is not null && await transaction.EndOnConnectionCloseAsync(cancellationToken).ConfigureAwait(false))
            ExcludeSessionFromPooling();

        ReleaseSession();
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

            transaction = new SnowflakeDbTransaction(this, _transactionFactory(this, isolationLevel));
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
    private SnowflakeDbException FailOpen(Exception exception, SessionOptions? options)
    {
        var carrier = ToCarrier(exception, options);
        _logger.OpenFailed(carrier);
        AbandonFailedOpen();
        return PublicExceptionFactory.CreateForFailedOpen(carrier);
    }

    // A ServiceException is not kept as the cause, for the reason given on SnowflakeException.FromCore.
    private TaskCanceledException CancelOpen(Exception cause)
    {
        AbandonFailedOpen();
        return new TaskCanceledException("Connecting was cancelled", cause is ServiceException ? null : cause);
    }

    private void AbandonFailedOpen()
    {
        lock (_transactionLock)
        {
            _activeTransaction?.Abandon();
            _activeTransaction = null;
        }

        _state = ConnectionState.Closed;
    }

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
        var session = _session;
        try
        {
            session?.Partition.Release(session);
        }
        catch (Exception exception)
        {
            throw PublicExceptionFactory.Create(SnowflakeException.ToCarrier(exception));
        }
        finally
        {
            _session = null;
            _state = ConnectionState.Closed;
        }
    }

    private void ExcludeSessionFromPooling()
    {
        if (_session is { } session)
            session.PreventPooling = true;
    }
}
