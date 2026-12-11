using System.Data;
using System.Data.Common;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.CompilerServices;
using System.Security;
using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Client;

public class SnowflakeDbConnection : DbConnection, ISnowflakeDbConnection, IConnectionHandleWrapper
{
    private readonly IDatabaseDriverService _driver;
    private readonly ILogger<SnowflakeDbConnection> _logger;
    private readonly IDsnHandler _dsnHandler;
    private string _connectionString = string.Empty;
    private ConnectionState _state = ConnectionState.Closed;
    private DatabaseHandle? _dbHandle;
    private ConnectionHandle? _connHandle;
    private readonly TransactionFactory _transactionFactory;
    private readonly LockObject _transactionLock = new();
    private SnowflakeDbTransaction? _activeTransaction;

    public SnowflakeDbConnection()
        : this(SfCoreTransport.Instance)
    {
    }

    public SnowflakeDbConnection(string connectionString)
        : this(SfCoreTransport.Instance)
    {
        _connectionString = connectionString;
    }

    internal SnowflakeDbConnection(ICoreTransport transport)
        : this(transport, LoggerProvider.GetLogger<SnowflakeDbConnection>(), null)
    {
    }

    internal SnowflakeDbConnection(
        ICoreTransport transport,
        ILogger<SnowflakeDbConnection> logger,
        TransactionFactory? transactionFactory) : this(new DatabaseDriverServiceClient(transport), DsnHandler.Instance, logger, transactionFactory)
    {
    }

    internal SnowflakeDbConnection(IDatabaseDriverService driver, IDsnHandler dsnHandler, ILogger<SnowflakeDbConnection> logger, TransactionFactory? transactionFactory)
    {
        _driver = driver;
        _dsnHandler = dsnHandler;
        _logger = logger;
        _transactionFactory = transactionFactory ?? ((connection, isolationLevel) => new SnowflakeTransaction(connection, () => new SnowflakeStatement(connection), _driver, LoggerProvider.GetLogger<SnowflakeTransaction>(), isolationLevel));
    }

    internal SnowflakeDbConnection(ICoreTransport transport, string connectionString)
        : this(transport)
    {
        _connectionString = connectionString;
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

    public string SessionId => throw new NotImplementedException("TODO next milestone");

    // TODO Open() and OpenAsync() do not read these properties; the connection string is the only source of connection options.
    public SecureString Password { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Passcode { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString OAuthClientSecret { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Token { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    ConnectionHandle? IConnectionHandleWrapper.ConnHandle => _connHandle;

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
        try
        {
            OpenSession();
        }
        catch (Exception exception)
        {
            throw FailOpen(exception);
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
        try
        {
            await OpenSessionAsync(cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception) when (IsCancellation(exception, cancellationToken))
        {
            throw CancelOpen(exception);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception);
        }

        _state = ConnectionState.Open;
    }

    public override void Close()
    {
        if (_state == ConnectionState.Closed)
        {
            return;
        }

        TakeActiveTransaction()?.EndOnConnectionClose();
        ReleaseHandles();
    }

    public bool IsOpen() => _state == ConnectionState.Open;

    /// <summary>Excludes this connection's session from pooling when the connection closes.</summary>
    /// <exception cref="Exception">Thrown when no session has been created for this connection.</exception>
    public void PreventPooling()
    {
        if (_connHandle is null)
        {
            throw new Exception(
                "Session not yet created for this connection. Unable to prevent the session from pooling");
        }
    }

    public async Task CloseAsync(CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
            await Task.FromCanceled(cancellationToken).ConfigureAwait(false);

        if (_state == ConnectionState.Closed)
            return;

        var transaction = TakeActiveTransaction();
        if (transaction is not null)
            await transaction.EndOnConnectionCloseAsync(cancellationToken).ConfigureAwait(false);

        ReleaseHandles();
    }

    public bool IsStillRunning(QueryStatus status) => status.IsStillRunning();

    public bool IsAnError(QueryStatus status) => status.IsAnError();

    internal bool HasActiveExplicitTransaction()
    {
        lock (_transactionLock)
            return _activeTransaction?.IsOpen == true;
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
    // of an INTERNAL_ERROR, as the old driver keeps it.
    private static SnowflakeException ToCarrier(Exception exception) => exception switch
    {
        SnowflakeException carrier => carrier,
        ServiceException service => SnowflakeException.FromCore(service),
        TransportException transport => SnowflakeException.FromCore(transport),
        _ => new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, exception, exception.Message),
    };

    // Built in the catch block rather than an exception filter: an exception thrown inside a filter
    // is swallowed, which would let the internal carrier escape to the caller.
    private SnowflakeDbException FailOpen(Exception exception)
    {
        var carrier = ToCarrier(exception);
        _logger.OpenFailed(carrier);
        ReleaseHandlesOfFailedOpen();
        return PublicExceptionFactory.CreateForFailedOpen(carrier);
    }

    // A ServiceException is not kept as the cause, for the reason given on SnowflakeException.FromCore.
    private TaskCanceledException CancelOpen(Exception cause)
    {
        ReleaseHandlesOfFailedOpen();
        return new TaskCanceledException("Connecting was cancelled", cause is ServiceException ? null : cause);
    }

    private void ReleaseHandlesOfFailedOpen()
    {
        lock (_transactionLock)
        {
            _activeTransaction?.Abandon();
            _activeTransaction = null;
        }

        if (_connHandle is not null)
        {
            TryRelease(() => _driver.ConnectionRelease(new ConnectionReleaseRequest { ConnHandle = _connHandle }), "connection");
            _connHandle = null;
        }

        if (_dbHandle is not null)
        {
            TryRelease(() => _driver.DatabaseRelease(new DatabaseReleaseRequest { DbHandle = _dbHandle }), "database");
            _dbHandle = null;
        }

        _state = ConnectionState.Closed;
    }

    private void TryRelease(Action release, string handleKind)
    {
        try
        {
            release();
        }
        catch (Exception ex)
        {
            _logger.LogWarning(SnowflakeException.ToCarrier(ex), "Failed to release the {HandleKind} handle of a connection that did not open", handleKind);
        }
    }

    private void OpenSession()
    {
        var options = ResolveOptions();

        try
        {
            _dbHandle = _driver.DatabaseNew(new DatabaseNewRequest()).DbHandle;
            _driver.DatabaseInit(new DatabaseInitRequest { DbHandle = _dbHandle });
            _connHandle = _driver.ConnectionNew(new ConnectionNewRequest()).ConnHandle;
            var setOptionsResponse = _driver.ConnectionSetOptions(BuildSetOptionsRequest(_connHandle, options));
            LogWarnings(setOptionsResponse);
            var initRequest = BuildInitRequest(_connHandle, _dbHandle);
            _driver.ConnectionInit(initRequest);
        }
        catch (ServiceException exception) when (exception.Error.Kind != ErrorKind.Cancelled)
        {
            throw ConnectionErrorMapper.FromCore(exception);
        }
        catch (TransportException exception)
        {
            throw SnowflakeException.FromCore(exception);
        }
    }

    private async Task OpenSessionAsync(CancellationToken cancellationToken)
    {
        var options = ResolveOptions();

        try
        {
            _dbHandle = (await _driver.DatabaseNewAsync(new DatabaseNewRequest(), cancellationToken).ConfigureAwait(false)).DbHandle;
            await _driver.DatabaseInitAsync(new DatabaseInitRequest { DbHandle = _dbHandle }, cancellationToken).ConfigureAwait(false);
            _connHandle = (await _driver.ConnectionNewAsync(new ConnectionNewRequest(), cancellationToken).ConfigureAwait(false)).ConnHandle;
            var setOptionsResponse = await _driver.ConnectionSetOptionsAsync(BuildSetOptionsRequest(_connHandle, options), cancellationToken)
                .ConfigureAwait(false);
            LogWarnings(setOptionsResponse);
            var initRequest = BuildInitRequest(_connHandle, _dbHandle);
            await _driver.ConnectionInitAsync(initRequest, cancellationToken).ConfigureAwait(false);
        }
        catch (ServiceException exception) when (exception.Error.Kind != ErrorKind.Cancelled)
        {
            throw ConnectionErrorMapper.FromCore(exception);
        }
        catch (TransportException exception)
        {
            throw SnowflakeException.FromCore(exception);
        }
    }

    /// <summary>Loads the connection string and resolves the options to send to sf_core, before any handle is created.</summary>
    /// <exception cref="SnowflakeDriverException">The connection string is malformed or a parameter is invalid.</exception>
    private ResolvedOptions ResolveOptions()
    {
        var store = new DsnParamStore(_logger);
        _dsnHandler.Load(_connectionString, store);
        return new ResolvedOptions(_dsnHandler.ToCoreOptions(store), !store.HasConnectionDetails());
    }

    private static ConnectionSetOptionsRequest BuildSetOptionsRequest(ConnectionHandle connHandle, ResolvedOptions options)
    {
        var request = new ConnectionSetOptionsRequest { ConnHandle = connHandle, NoConnectionDetails = options.NoConnectionDetails };
        request.Options.Add(options.Options);
        return request;
    }

    private void LogWarnings(ConnectionSetOptionsResponse response)
    {
        foreach (var warning in response.Warnings)
            _logger.CoreOptionWarning(warning.Parameter, warning.Message);
    }

    private static ConnectionInitRequest BuildInitRequest(ConnectionHandle connHandle, DatabaseHandle dbHandle) => new()
    {
        ConnHandle = connHandle,
        DbHandle = dbHandle,
        WrapperIdentity = DriverMetadata.WrapperIdentity,
    };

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

    private void ReleaseHandles()
    {
        if (_connHandle is not null)
        {
            _driver.ConnectionClose(new ConnectionCloseRequest { ConnHandle = _connHandle });
            _driver.ConnectionRelease(new ConnectionReleaseRequest { ConnHandle = _connHandle });
            _connHandle = null;
        }

        if (_dbHandle is not null)
        {
            _driver.DatabaseRelease(new DatabaseReleaseRequest { DbHandle = _dbHandle });
            _dbHandle = null;
        }

        _state = ConnectionState.Closed;
    }

    private sealed record ResolvedOptions(MapField<string, ConfigSetting> Options, bool NoConnectionDetails);
}
