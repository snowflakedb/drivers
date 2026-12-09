using System.Text;
using Google.Protobuf;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using NSubstitute.Extensions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests;

[Trait("Category", "Unit")]
public sealed class SnowflakeDbConnectionTest
{
    private const string ConnectionString = "account=testaccount;user=testuser;password=testpassword";
    private const string ConnectionInit = "connection_init";

    private readonly ICoreTransport _transport = Substitute.For<ICoreTransport>();
    private readonly List<string> _calls = [];
    private readonly Dictionary<string, TransportResponse> _failures = [];
    private readonly Dictionary<string, Exception> _thrown = [];

    public SnowflakeDbConnectionTest()
    {
        _transport.HandleMessage(default!, default!, default!).ReturnsForAnyArgs(call => Respond(call.ArgAt<string>(1)));
        _transport.HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call => Task.FromResult(Respond(call.ArgAt<string>(1))));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task LoginFailureIsAnAuthenticationExceptionWithTheServerDiagnosticsAsync()
    {
        FailWith(ConnectionInit, new DriverException { Message = "Incorrect username or password was specified.", Kind = ErrorKind.LoginError, VendorCode = 390100, SqlState = "08004" });

        using var connection = NewConnection();
        var sync = Assert.Throws<SnowflakeAuthenticationException>(connection.Open);
        var async = await Assert.ThrowsAsync<SnowflakeAuthenticationException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.All([sync, async], exception =>
        {
            Assert.Equal(390100, exception.ErrorCode);
            Assert.Equal("08004", exception.SqlState);
            Assert.False(exception.RequiresReauthentication);
        });
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailureOfNoNarrowerKindIsAConnectionExceptionWithConnectionFailureSqlState()
    {
        FailWith(ConnectionInit, new DriverException { Message = "connection refused", Kind = ErrorKind.Io, IoClass = IoClass.Network });

        using var connection = NewConnection();
        var exception = Assert.Throws<SnowflakeConnectionException>(connection.Open);

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
        Assert.Equal("08006", exception.SqlState);
        Assert.Contains("connection refused", exception.Message);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransportFailureIsAConnectionExceptionCausedByIt()
    {
        _failures[ConnectionInit] = new TransportResponse(TransportResponse.CodeTransportError, new ArraySegment<byte>(Encoding.UTF8.GetBytes("transport down")), null!);

        using var connection = NewConnection();
        var exception = Assert.Throws<SnowflakeConnectionException>(connection.Open);

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
        Assert.Equal("08006", exception.SqlState);
        Assert.IsType<TransportException>(exception.InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingSettingIsAConfigurationExceptionWithoutAConnectionFailureSqlState()
    {
        FailWith(ConnectionInit, new DriverException { Message = "Missing required parameter: account", Kind = ErrorKind.MissingParameter });

        using var connection = NewConnection();
        var exception = Assert.Throws<SnowflakeConfigurationException>(connection.Open);

        Assert.Equal(SFError.MISSING_CONNECTION_PROPERTY.GetErrorCode(), exception.ErrorCode);
        Assert.Null(exception.SqlState);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CoreErrorDetailsDoNotReachTheConnectionException()
    {
        var error = Core.UniversalCoreErrorDetails.Error();
        error.Kind = ErrorKind.LoginError;
        FailWith(ConnectionInit, error);

        using var connection = NewConnection();
        var exception = Assert.Throws<SnowflakeAuthenticationException>(connection.Open);

        Assert.Null(exception.InnerException);
        Assert.DoesNotContain(Core.UniversalCoreErrorDetails.Marker, exception.ToString());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailedOpenReleasesTheHandlesItCreatedAndCanBeRetried()
    {
        FailWith(ConnectionInit, new DriverException { Message = "Incorrect username or password was specified.", Kind = ErrorKind.LoginError, VendorCode = 390100 });
        using var connection = NewConnection();

        Assert.Throws<SnowflakeAuthenticationException>(connection.Open);

        Assert.Equal(["database_new", "database_init", "connection_new", "connection_set_options", ConnectionInit, "connection_release", "database_release"], _calls);
        _failures.Clear();
        connection.Open();
        Assert.Equal(ConnectionState.Open, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailureToReleaseAHandleKeepsTheOriginalErrorAndReleasesTheOtherHandle()
    {
        FailWith(ConnectionInit, new DriverException { Message = "Incorrect username or password was specified.", Kind = ErrorKind.LoginError, VendorCode = 390100 });
        FailWith("connection_release", new DriverException { Message = "release rejected" });
        using var connection = NewConnection();

        var exception = Assert.Throws<SnowflakeAuthenticationException>(connection.Open);

        Assert.Equal(390100, exception.ErrorCode);
        Assert.Equal("database_release", _calls[_calls.Count - 1]);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task FailureThatIsNotADriverErrorIsAConnectionExceptionCausedByItAndReleasesTheHandlesAsync()
    {
        var cause = new InvalidOperationException("sf_core passed a null response pointer.");
        _thrown[ConnectionInit] = cause;
        using var connection = NewConnection();

        var sync = Assert.Throws<SnowflakeConnectionException>(connection.Open);
        var syncCalls = new List<string>(_calls);
        _calls.Clear();
        var async = await Assert.ThrowsAsync<SnowflakeConnectionException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.All([sync, async], exception =>
        {
            Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
            Assert.Equal("08006", exception.SqlState);
            Assert.Same(cause, exception.InnerException);
        });
        Assert.All([syncCalls, _calls], calls => Assert.Equal(["connection_release", "database_release"], calls.GetRange(calls.Count - 2, 2)));
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResponseThatDoesNotParseReleasesTheHandleCreatedBeforeIt()
    {
        _failures["connection_new"] = new TransportResponse(TransportResponse.CodeSuccess, new ArraySegment<byte>([0xFF]), null!);
        using var connection = NewConnection();

        var exception = Assert.Throws<SnowflakeConnectionException>(connection.Open);

        Assert.IsType<InvalidProtocolBufferException>(exception.InnerException);
        Assert.Equal(["database_new", "database_init", "connection_new", "database_release"], _calls);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReleaseFailureThatIsNotACoreErrorKeepsTheOriginalErrorAndReleasesTheOtherHandle()
    {
        FailWith(ConnectionInit, new DriverException { Message = "Incorrect username or password was specified.", Kind = ErrorKind.LoginError, VendorCode = 390100 });
        _thrown["connection_release"] = new InvalidOperationException("release failed");
        using var connection = NewConnection();

        var exception = Assert.Throws<SnowflakeAuthenticationException>(connection.Open);

        Assert.Equal(390100, exception.ErrorCode);
        Assert.Equal("database_release", _calls[_calls.Count - 1]);
        Assert.Equal(ConnectionState.Closed, connection.State);
        _thrown.Clear();
        _failures.Clear();
        connection.Open();
        Assert.Equal(ConnectionState.Open, connection.State);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;user")]
    [InlineData("account='unterminated")]
    public async Task MalformedConnectionStringIsAConfigurationExceptionBeforeAnyCoreCallAsync(string connectionString)
    {
        using var connection = new SnowflakeDbConnection(_transport, NullLogger<SnowflakeDbConnection>.Instance) { ConnectionString = connectionString };

        var sync = Assert.Throws<SnowflakeConfigurationException>(connection.Open);
        var async = await Assert.ThrowsAsync<SnowflakeConfigurationException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.All([sync, async], exception =>
        {
            Assert.Equal(SFError.INVALID_CONNECTION_STRING.GetErrorCode(), exception.ErrorCode);
            Assert.Null(exception.SqlState);
            Assert.IsType<ArgumentException>(exception.InnerException);
        });
        Assert.Empty(_calls);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task OpenOnAnOpenConnectionFailsWithConnectionAlreadyOpenWhileOpenAsyncReturnsAsync()
    {
        using var connection = NewConnection();
        connection.Open();
        _calls.Clear();

        var exception = Assert.Throws<SnowflakeConnectionException>(connection.Open);
        await connection.OpenAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(270076, exception.ErrorCode);
        Assert.Null(exception.SqlState);
        Assert.Equal("Error: The connection is already open. Close it before opening it again. SqlState: , VendorCode: 270076, QueryId: ", exception.Message);
        Assert.Empty(_calls);
        Assert.Equal(ConnectionState.Open, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CancelledOpenAsyncIsATaskCanceledExceptionAndReleasesTheHandlesAsync()
    {
        using var cancellation = new CancellationTokenSource();
        _transport.Configure().HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call =>
        {
            var method = call.ArgAt<string>(1);
            if (method != ConnectionInit)
                return Task.FromResult(Respond(method));

            _calls.Add(method);
            cancellation.Cancel();
            return Task.FromCanceled<TransportResponse>(cancellation.Token);
        });
        using var connection = NewConnection();

        var exception = await Assert.ThrowsAsync<TaskCanceledException>(() => connection.OpenAsync(cancellation.Token)).ConfigureAwait(false);

        Assert.Equal("Connecting was cancelled", exception.Message);
        Assert.Equal(cancellation.Token, Assert.IsAssignableFrom<OperationCanceledException>(exception.InnerException).CancellationToken);
        Assert.Equal(["connection_release", "database_release"], _calls.GetRange(_calls.Count - 2, 2));
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task CoreErrorAfterCancellationIsATaskCanceledExceptionWithoutTheCoreErrorAsync()
    {
        using var cancellation = new CancellationTokenSource();
        _transport.Configure().HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call =>
        {
            var method = call.ArgAt<string>(1);
            if (method == ConnectionInit)
                cancellation.Cancel();

            return Task.FromResult(method == ConnectionInit
                ? ApplicationError(new DriverException { Message = "login cancelled", Kind = ErrorKind.Cancelled })
                : Respond(method));
        });
        using var connection = NewConnection();

        var exception = await Assert.ThrowsAsync<TaskCanceledException>(() => connection.OpenAsync(cancellation.Token)).ConfigureAwait(false);

        Assert.Null(exception.InnerException);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task LoginFailureWhileTheTokenIsCancelledIsStillAnAuthenticationExceptionAsync()
    {
        using var cancellation = new CancellationTokenSource();
        _transport.Configure().HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call =>
        {
            var method = call.ArgAt<string>(1);
            if (method == ConnectionInit)
                cancellation.Cancel();

            return Task.FromResult(method == ConnectionInit
                ? ApplicationError(new DriverException { Message = "Incorrect username or password was specified.", Kind = ErrorKind.LoginError, VendorCode = 390100, SqlState = "08004" })
                : Respond(method));
        });
        using var connection = NewConnection();

        var exception = await Assert.ThrowsAsync<SnowflakeAuthenticationException>(() => connection.OpenAsync(cancellation.Token)).ConfigureAwait(false);

        Assert.Equal(390100, exception.ErrorCode);
        Assert.Equal(ConnectionState.Closed, connection.State);
    }

    private static TransportResponse ApplicationError(DriverException error) =>
        new(TransportResponse.CodeApplicationError, new ArraySegment<byte>(error.ToByteArray()), null!);

    private static TransportResponse Success(IMessage response) =>
        new(TransportResponse.CodeSuccess, new ArraySegment<byte>(response.ToByteArray()), null!);

    private SnowflakeDbConnection NewConnection() =>
        new(_transport, NullLogger<SnowflakeDbConnection>.Instance) { ConnectionString = ConnectionString };

    private void FailWith(string method, DriverException error) => _failures[method] = ApplicationError(error);

    private TransportResponse Respond(string method)
    {
        _calls.Add(method);
        if (_thrown.TryGetValue(method, out var exception))
            throw exception;

        if (_failures.TryGetValue(method, out var failure))
            return failure;

        return method switch
        {
            "database_new" => Success(new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = 1, Magic = 101 } }),
            "connection_new" => Success(new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = 2, Magic = 202 } }),
            _ => new TransportResponse(TransportResponse.CodeSuccess, new ArraySegment<byte>([]), null!),
        };
    }
}
