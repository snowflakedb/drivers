using System.Data;
using System.Data.Common;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.CompilerServices;
using System.Security;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Client;

public sealed class SnowflakeDbConnection : DbConnection, ISnowflakeDbConnection, IConnectionHandleWrapper
{
    private readonly IDatabaseDriverService _driver;
    private readonly ILogger<SnowflakeDbConnection> _logger;
    private string _connectionString = string.Empty;
    private ConnectionState _state = ConnectionState.Closed;
    private DatabaseHandle? _dbHandle;
    private ConnectionHandle? _connHandle;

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
        : this(transport, LoggerProvider.GetLogger<SnowflakeDbConnection>())
    {
    }

    internal SnowflakeDbConnection(ICoreTransport transport, ILogger<SnowflakeDbConnection> logger)
    {
        _driver = new DatabaseDriverServiceClient(transport);
        _logger = logger;
    }

    internal SnowflakeDbConnection(ICoreTransport transport, string connectionString)
        : this(transport)
    {
        _connectionString = connectionString;
    }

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

    // TODO Open() and OpenAsync() do not read these properties; ConnectionStringParser is the only source of connection options.
    public SecureString Password { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Passcode { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString OAuthClientSecret { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    public SecureString Token { get; set => throw new NotImplementedException(SecretSetterNotSupported()); } = null!;

    ConnectionHandle? IConnectionHandleWrapper.ConnHandle => _connHandle;

    internal IDatabaseDriverService Driver => _driver;

    internal DatabaseHandle? DbHandle => _dbHandle;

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
            var parser = ParseConnectionString();

            _dbHandle = _driver.DatabaseNew(new DatabaseNewRequest()).DbHandle;
            _driver.DatabaseInit(new DatabaseInitRequest { DbHandle = _dbHandle });

            _connHandle = _driver.ConnectionNew(new ConnectionNewRequest()).ConnHandle;

            var setOptionsReq = new ConnectionSetOptionsRequest
            {
                ConnHandle = _connHandle,
                NoConnectionDetails = parser.IsEmpty,
            };
            setOptionsReq.Options.Add(parser.ToProtoOptions());
            _driver.ConnectionSetOptions(setOptionsReq);

            _driver.ConnectionInit(new ConnectionInitRequest
            {
                ConnHandle = _connHandle,
                DbHandle = _dbHandle,
                WrapperIdentity = BuildWrapperIdentity(),
            });

            _state = ConnectionState.Open;
        }
        catch (Exception exception)
        {
            throw FailOpen(exception);
        }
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
            var parser = ParseConnectionString();

            var dbNewResp = await _driver.DatabaseNewAsync(new DatabaseNewRequest(), cancellationToken).ConfigureAwait(false);
            _dbHandle = dbNewResp.DbHandle;
            await _driver.DatabaseInitAsync(new DatabaseInitRequest { DbHandle = _dbHandle }, cancellationToken).ConfigureAwait(false);

            var connNewResp = await _driver.ConnectionNewAsync(new ConnectionNewRequest(), cancellationToken).ConfigureAwait(false);
            _connHandle = connNewResp.ConnHandle;

            var setOptionsReq = new ConnectionSetOptionsRequest
            {
                ConnHandle = _connHandle,
                NoConnectionDetails = parser.IsEmpty,
            };
            setOptionsReq.Options.Add(parser.ToProtoOptions());
            await _driver.ConnectionSetOptionsAsync(setOptionsReq, cancellationToken).ConfigureAwait(false);

            await _driver.ConnectionInitAsync(new ConnectionInitRequest
            {
                ConnHandle = _connHandle,
                DbHandle = _dbHandle,
                WrapperIdentity = BuildWrapperIdentity(),
            }, cancellationToken).ConfigureAwait(false);

            _state = ConnectionState.Open;
        }
        catch (Exception exception) when (IsCancellation(exception, cancellationToken))
        {
            throw CancelOpen(exception);
        }
        catch (Exception exception)
        {
            throw FailOpen(exception);
        }
    }

    public override void Close()
    {
        if (_state == ConnectionState.Closed)
        {
            return;
        }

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

    public Task CloseAsync(CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
            return Task.FromCanceled(cancellationToken);

        try
        {
            Close();
            return Task.CompletedTask;
        }
        catch (Exception e)
        {
            return Task.FromException(e);
        }
    }

    public bool IsStillRunning(QueryStatus status) => status.IsStillRunning();

    public bool IsAnError(QueryStatus status) => status.IsAnError();

    protected override DbTransaction BeginDbTransaction(IsolationLevel isolationLevel) =>
        throw new NotImplementedException();

    protected override DbCommand CreateDbCommand() =>
        new SnowflakeDbCommand { Connection = this };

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

    private ConnectionStringParser ParseConnectionString()
    {
        try
        {
            return new ConnectionStringParser(_connectionString);
        }
        catch (ArgumentException exception)
        {
            throw new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, exception, exception.Message);
        }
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
        _logger.LogError(carrier, "Opening the connection failed.");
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
            _logger.LogWarning(ToCarrier(ex), "Failed to release the {HandleKind} handle of a connection that did not open", handleKind);
        }
    }

    private static string SecretSetterNotSupported([CallerMemberName] string? propertyName = null) =>
        $"Setting {propertyName} is not supported yet; supply it in the connection string.";

    private static WrapperIdentity BuildWrapperIdentity() => new()
    {
        DriverName = ".NET",
        DriverVersion = "7.0.0-rc0",
        LanguageRuntime = ".NET",
        LanguageVersion = Environment.Version.ToString(),
    };
}
