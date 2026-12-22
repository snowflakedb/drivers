using System.Collections.Concurrent;
using System.Data;
using System.Text;
using Google.Protobuf;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using NSubstitute.Extensions;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests;

[Trait("Category", "Unit")]
public sealed partial class SnowflakeDbConnectionTest
{
    private const string ConnectionString = "account=testaccount;user=testuser;password=testpassword;poolingEnabled=false";
    private const string ConnectionInit = "connection_init";
    private const string TransactionRollback = "transaction_rollback";

    private readonly ICoreTransport _transport = Substitute.For<ICoreTransport>();
    private readonly List<string> _calls = [];
    private readonly Dictionary<string, TransportResponse> _failures = [];
    private readonly Dictionary<string, Exception> _thrown = [];
    private readonly ConcurrentQueue<ISnowflakeTransaction> _inners = new();
    private readonly ManualResetEventSlim _beginGate = new(initialState: true);
    private Exception? _beginFailure;
    private IsolationLevel? _requestedIsolationLevel;
    private readonly List<ConnectionSetOptionsRequest> _setOptionsRequests = [];

    public SnowflakeDbConnectionTest()
    {
        _transport.HandleMessage(default!, default!, default!).ReturnsForAnyArgs(call => Respond(call.ArgAt<string>(1), call.ArgAt<byte[]>(2)));
        _transport.HandleMessageAsync(default!, default!, default!, default).ReturnsForAnyArgs(call => Task.FromResult(Respond(call.ArgAt<string>(1), call.ArgAt<byte[]>(2))));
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

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("true", true)]
    [InlineData("false", false)]
    public async Task NumberOverflowAsStringIsReadOnOpenAndNotSentToTheCoreAsync(string value, bool expected)
    {
        using var connection = Connection($"{ConnectionString};allow_number_overflow_as_string={value};poolingEnabled=false");

        connection.Open();
        var afterSyncOpen = ((IConnectionHandleWrapper)connection).NumberOverflowAsString;
        connection.Close();
        await connection.OpenAsync(CancellationToken.None).ConfigureAwait(false);

        Assert.Equal(expected, afterSyncOpen);
        Assert.Equal(expected, ((IConnectionHandleWrapper)connection).NumberOverflowAsString);
        Assert.Equal(2, _setOptionsRequests.Count);
        Assert.All(_setOptionsRequests, request => Assert.DoesNotContain(request.Options.Keys, key => key.Equals("allow_number_overflow_as_string", StringComparison.OrdinalIgnoreCase)));
        Assert.All(_setOptionsRequests, request => Assert.Equal("testaccount", request.Options["account"].StringValue));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NumberOverflowAsStringIsOffUnlessTheConnectionStringSetsIt()
    {
        using var connection = NewConnection();

        Assert.False(((IConnectionHandleWrapper)connection).NumberOverflowAsString);
        connection.Open();
        Assert.False(((IConnectionHandleWrapper)connection).NumberOverflowAsString);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task InvalidNumberOverflowAsStringIsAConfigurationExceptionBeforeAnyCoreCallAsync()
    {
        using var connection = Connection($"{ConnectionString};ALLOW_NUMBER_OVERFLOW_AS_STRING=yes");

        var sync = Assert.Throws<SnowflakeConfigurationException>(connection.Open);
        var async = await Assert.ThrowsAsync<SnowflakeConfigurationException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.All([sync, async], exception =>
        {
            Assert.Equal(SFError.INVALID_CONNECTION_STRING.GetErrorCode(), exception.ErrorCode);
            Assert.Null(exception.SqlState);
            Assert.Null(exception.InnerException);
            Assert.Equal(
                "Error: Connection string is invalid: Invalid value of parameter ALLOW_NUMBER_OVERFLOW_AS_STRING. SqlState: , VendorCode: 270008, QueryId: ",
                exception.Message);
        });
        Assert.Empty(_calls);
        Assert.Equal(ConnectionState.Closed, connection.State);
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
        using var connection = Connection(connectionString);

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

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(IsolationLevel.Unspecified)]
    [InlineData(IsolationLevel.Serializable)]
    public void BeginTransactionPassesRequestedIsolationLevelToTransaction(IsolationLevel level)
    {
        using var connection = NewOpenConnection();

        using var transaction = connection.BeginTransaction(level);

        Assert.Equal(level, _requestedIsolationLevel);
        Assert.Equal(1, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailedBeginIsThrownAsSnowflakeDbException()
    {
        using var connection = NewOpenConnection();
        _beginFailure = new SnowflakeDriverException(SFError.UNSUPPORTED_FEATURE, null);

        var exception = Assert.ThrowsAny<SnowflakeDbException>(() => connection.BeginTransaction());

        Assert.Equal(SFError.UNSUPPORTED_FEATURE.GetErrorCode(), exception.ErrorCode);
        Assert.False(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransactionWhileTransactionActiveThrowsTransactionAlreadyActive()
    {
        using var connection = NewOpenConnection();
        using var first = connection.BeginTransaction();

        var exception = Assert.ThrowsAny<SnowflakeDbException>(() => connection.BeginTransaction());

        Assert.Equal(270077, exception.ErrorCode);
        Assert.Equal(1, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransactionAfterCommitSucceeds()
    {
        using var connection = NewOpenConnection();
        using (var first = connection.BeginTransaction())
            first.Commit();

        using var second = connection.BeginTransaction();

        Assert.Equal(2, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
        Assert.True(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransactionAfterRollbackSucceeds()
    {
        using var connection = NewOpenConnection();
        using (var first = connection.BeginTransaction())
            first.Rollback();

        using var second = connection.BeginTransaction();

        Assert.Equal(2, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
        Assert.True(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BeginTransactionAfterDisposeSucceeds()
    {
        using var connection = NewOpenConnection();
        var first = connection.BeginTransaction();
        first.Dispose();

        Assert.NotEqual(TransactionState.Active, _inners.Last().State);
        using var second = connection.BeginTransaction();

        Assert.NotSame(first, second);
        Assert.Equal(2, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FailedBeginReleasesClaim()
    {
        using var connection = NewOpenConnection();
        _beginFailure = new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, null, "begin rejected");

        var exception = Assert.ThrowsAny<SnowflakeDbException>(() => connection.BeginTransaction());
        _beginFailure = null;
        using var transaction = connection.BeginTransaction();

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
        Assert.True(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task ConcurrentBeginTransactionAllowsExactlyOneAsync()
    {
        const int Callers = 8;
        using var connection = NewOpenConnection();
        _beginGate.Reset();

        var attempts = Enumerable.Range(0, Callers)
            .Select(_ => Task.Factory.StartNew(() => Record(connection), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default))
            .ToList();
        var losersFinished = SpinWait.SpinUntil(() => attempts.Count(attempt => attempt.IsCompleted) >= Callers - 1, TimeSpan.FromSeconds(5));
        _beginGate.Set();
        Assert.True(losersFinished);
        var outcomes = await Task.WhenAll(attempts).ConfigureAwait(false);

        Assert.Single(outcomes, outcome => outcome == 0);
        Assert.Equal(Callers - 1, outcomes.Count(outcome => outcome == 270077));
        Assert.Equal(1, InnerCalls(nameof(ISnowflakeTransaction.Begin)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginInFlightCountsAsOpenTransactionAsync()
    {
        using var connection = NewOpenConnection();
        _beginGate.Reset();

        var begin = Task.Factory.StartNew(connection.BeginTransaction, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        var started = SpinWait.SpinUntil(connection.HasActiveExplicitTransaction, TimeSpan.FromSeconds(5));
        var second = Record(connection);
        _beginGate.Set();
        using var transaction = await begin.ConfigureAwait(false);

        Assert.True(started);
        Assert.Equal(270077, second);
        Assert.True(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasActiveExplicitTransactionTracksLifecycle()
    {
        using var connection = NewOpenConnection();
        Assert.False(connection.HasActiveExplicitTransaction());

        var first = connection.BeginTransaction();
        Assert.True(connection.HasActiveExplicitTransaction());
        first.Commit();
        Assert.False(connection.HasActiveExplicitTransaction());

        var second = connection.BeginTransaction();
        Assert.True(connection.HasActiveExplicitTransaction());
        second.Dispose();
        Assert.False(connection.HasActiveExplicitTransaction());

        using var third = connection.BeginTransaction();
        connection.Close();
        Assert.False(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CloseRollsBackActiveTransactionBeforeClosingConnection()
    {
        using var connection = NewOpenConnection();
        using var transaction = connection.BeginTransaction();
        _calls.Clear();

        connection.Close();

        Assert.Equal([TransactionRollback, "connection_close", "connection_release", "database_release"], _calls);
        Assert.Equal(1, InnerCalls(nameof(ISnowflakeTransaction.Abandon)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CloseWithoutTransactionSendsNoRollback()
    {
        using var connection = NewOpenConnection();
        using (var transaction = connection.BeginTransaction())
            transaction.Commit();
        _calls.Clear();

        connection.Close();

        Assert.Equal(["connection_close", "connection_release", "database_release"], _calls);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TransactionDisposedAfterCloseDoesNotSendRollback()
    {
        using var connection = NewOpenConnection();
        var transaction = connection.BeginTransaction();
        connection.Close();
        _calls.Clear();

        transaction.Dispose();

        Assert.Empty(_calls);
    }

    private int Record(SnowflakeDbConnection connection)
    {
        try
        {
            connection.BeginTransaction();
            return 0;
        }
        catch (SnowflakeDbException exception)
        {
            return exception.ErrorCode;
        }
    }

    private void BeginInner(InnerState state)
    {
        _beginGate.Wait(TimeSpan.FromSeconds(10));
        if (_beginFailure is not null)
        {
            state.Value = TransactionState.Finished;
            throw _beginFailure;
        }

        state.Value = TransactionState.Active;
    }

    private SnowflakeDbConnection NewOpenConnection()
    {
        var connection = NewConnection();
        connection.Open();
        return connection;
    }

    private static TransportResponse ApplicationError(DriverException error) =>
        new(TransportResponse.CodeApplicationError, new ArraySegment<byte>(error.ToByteArray()), null!);

    private static TransportResponse Success(IMessage response) =>
        new(TransportResponse.CodeSuccess, new ArraySegment<byte>(response.ToByteArray()), null!);

    private SnowflakeDbConnection NewConnection() => Connection(ConnectionString);

    private SnowflakeDbConnection Connection(string connectionString) =>
        new(
            new DatabaseDriverServiceClient(_transport),
            string.Empty,
            DsnHandler.Instance,
            new SnowflakeDbConnectionPool.PartitionRegistry(ConnectionPoolConfigParser.Instance),
            NullLogger<SnowflakeDbConnection>.Instance,
            CreateTransaction)
        {
            ConnectionString = connectionString,
        };

    private ISnowflakeTransaction CreateTransaction(SnowflakeDbConnection connection, IsolationLevel isolationLevel)
    {
        _requestedIsolationLevel = isolationLevel;
        var state = new InnerState();
        var inner = Substitute.For<ISnowflakeTransaction>();
        inner.State.Returns(_ => state.Value);
        inner.When(x => x.Begin()).Do(_ => BeginInner(state));
        inner.BeginAsync(Arg.Any<CancellationToken>()).Returns(_ =>
        {
            BeginInner(state);
            return Task.CompletedTask;
        });
        inner.When(x => x.Commit()).Do(_ => state.Value = TransactionState.Finished);
        inner.When(x => x.Rollback()).Do(_ => state.Value = TransactionState.Finished);
        inner.When(x => x.RollbackOrAbandon()).Do(_ =>
        {
            if (state.Value != TransactionState.Active)
                return;

            _calls.Add(TransactionRollback);
            state.Value = TransactionState.Finished;
        });
        inner.When(x => x.Abandon()).Do(_ => state.Value = TransactionState.Finished);
        _inners.Enqueue(inner);
        return inner;
    }

    private int InnerCalls(string method) =>
        _inners.Sum(inner => inner.ReceivedCalls().Count(call => call.GetMethodInfo().Name == method));

    private void FailWith(string method, DriverException error) => _failures[method] = ApplicationError(error);

    private TransportResponse Respond(string method, byte[]? request = null)
    {
        _calls.Add(method);
        if (method == "connection_set_options" && request is not null)
            _setOptionsRequests.Add(ConnectionSetOptionsRequest.Parser.ParseFrom(request));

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

    private sealed class InnerState
    {
        public volatile TransactionState Value = TransactionState.Pending;
    }
}
