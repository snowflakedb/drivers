using System.Data;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core;

/// <summary>
/// The explicit transaction of one connection. <c>BEGIN</c> runs as a statement; commit and rollback
/// use the sf_core connection RPCs.
/// </summary>
/// <remarks>
/// The transaction is pending from construction until <c>BEGIN</c> succeeds or fails, so a connection that holds it
/// can refuse a second transaction while the first one is still beginning.
/// A <c>BEGIN</c> that the server rejects, or that fails before it is sent, abandons the transaction.
/// A <c>BEGIN</c> whose outcome is unknown (cancellation or a transport failure) also abandons the transaction, after a
/// best-effort rollback that clears a transaction the server may already have started; a failing rollback is logged and
/// sets <see cref="MayHoldSessionTransaction"/>.
/// Commit and rollback on an abandoned transaction throw <see cref="InvalidOperationException"/>; on a finished one they are ignored.
/// A commit or rollback in flight holds the finishing state, so a concurrent commit, rollback or dispose sends nothing.
/// A failed commit or rollback returns the transaction to active so that a later rollback can still run;
/// a rollback that releases the transaction (dispose or close) abandons it and sets
/// <see cref="MayHoldSessionTransaction"/> when it fails.
/// The state changes under a lock that is never held across sf_core call, and an abandon never replaces a finished state.
/// </remarks>
internal sealed class SnowflakeTransaction : ISnowflakeTransaction
{
    private const string BeginSql = "BEGIN";
    private static readonly TimeSpan UncertainBeginRollbackTimeout = TimeSpan.FromSeconds(30);
    private static readonly SnowflakeStatementCtx BeginCtx = new(BeginSql, null, null, DescribeOnly: false, Bindings: ParameterBindings.None);

    private readonly IConnectionHandleWrapper _connection;
    private readonly StatementFactory _statementFactory;
    private readonly IDatabaseDriverService _driver;
    private readonly ILogger<SnowflakeTransaction> _logger;

    private TransactionStateEnvelope _stateEnvelope;
    private volatile bool _mayHoldSessionTransaction;

    internal SnowflakeTransaction(
        IConnectionHandleWrapper connection,
        StatementFactory statementFactory,
        IDatabaseDriverService driver,
        ILogger<SnowflakeTransaction> logger,
        IsolationLevel isolationLevel = IsolationLevel.ReadCommitted)
    {
        IsolationLevel = isolationLevel == IsolationLevel.Unspecified ? IsolationLevel.ReadCommitted : isolationLevel;
        _connection = connection;
        _statementFactory = statementFactory;
        _driver = driver;
        _logger = logger;

        _stateEnvelope = new TransactionStateEnvelope(TransactionState.Pending);
    }

    internal delegate ISnowflakeStatement StatementFactory();

    public IsolationLevel IsolationLevel { get; }

    public TransactionState State => _stateEnvelope.State;

    public bool MayHoldSessionTransaction => _mayHoldSessionTransaction;

    public void Begin() => SyncOverAsync.Wait(token => BeginCoreAsync(false, token));

    public Task BeginAsync(CancellationToken cancellationToken) => BeginCoreAsync(true, cancellationToken);

    public void Commit() => SyncOverAsync.Wait(token => CommitCoreAsync(false, token));

    public Task CommitAsync(CancellationToken cancellationToken) => CommitCoreAsync(true, cancellationToken);

    public void Rollback() => SyncOverAsync.Wait(token => RollbackCoreAsync(false, token));

    public Task RollbackAsync(CancellationToken cancellationToken) => RollbackCoreAsync(true, cancellationToken);

    public Task<bool> RollbackOrAbandonAsync(CancellationToken cancellationToken) => RollbackOrAbandonCoreAsync(true, cancellationToken);

    public bool RollbackOrAbandon() => SyncOverAsync.Wait(token => RollbackOrAbandonCoreAsync(false, token));

    public void Abandon() => TransactionStateEnvelope.TransitionUnlessFinished(ref _stateEnvelope, TransactionState.Abandoned);

    private async Task BeginCoreAsync(bool isAsync, CancellationToken cancellationToken)
    {
        _logger.LogDebug("Beginning a transaction");
        var beginSent = false;
        try
        {
            if (IsolationLevel != IsolationLevel.ReadCommitted)
                throw new SnowflakeDriverException(SFError.UNSUPPORTED_FEATURE, null);

            if (_connection.ConnHandle is null)
                throw new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);

            using var statement = _statementFactory();
            beginSent = true;
            if (isAsync)
                await statement.ExecuteNonQueryAsync(BeginCtx, null, cancellationToken).ConfigureAwait(false);
            else
                statement.ExecuteNonQuery(BeginCtx, null);
        }
        catch (Exception ex)
        {
            await OnBeginStatementFailAsync(isAsync, beginSent, ex).ConfigureAwait(false);
            if (ex is OperationCanceledException)
                throw;

            throw SnowflakeException.ToCarrier(ex, "Beginning the transaction failed");
        }

        if (!TransactionStateEnvelope.TryTransition(ref _stateEnvelope, TransactionState.Pending, TransactionState.Active, out _))
            throw new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);
    }

    private async Task OnBeginStatementFailAsync(bool isAsync, bool startedSend, Exception exception)
    {
        var handle = _connection.ConnHandle;
        var hasTypeInChain = exception.HasTypeInChain<TransportException>()
                             || exception.HasTypeInChain<OperationCanceledException>()
                             || exception.HasTypeInChain<SnowflakeCancellationException>();
        if (!startedSend || handle is null || !hasTypeInChain)
        {
            Abandon();
            return;
        }

        // The rollback ends whatever transaction the session has open, not only one this BEGIN may have started, so
        // uncommitted work already open on the session (for example under AUTOCOMMIT=false) is rolled back too. This is
        // an accepted limitation: a session transaction is ambient state shared by every command on the connection, so
        // once transactions are in use the connection is not safe to share between concurrent callers, and the wrapper
        // cannot tell a transaction this BEGIN started from one that was already open.
        using var rollbackCts = new CancellationTokenSource(UncertainBeginRollbackTimeout);
        try
        {
            var request = new ConnectionRollbackRequest { ConnHandle = handle };
            await DispatchAsync(isAsync, () => _driver.ConnectionRollback(request),
                    () => _driver.ConnectionRollbackAsync(request, rollbackCts.Token), rollbackCts.Token)
                .ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is SnowflakeException or ServiceException or TransportException)
        {
            _mayHoldSessionTransaction = true;
            _logger.LogWarning(ex, "Rolling back after a begin with an unknown outcome failed");
        }

        Abandon();
    }

    private Task CommitCoreAsync(bool isAsync, CancellationToken cancellationToken) =>
        FinishAsync("commit", (handle, token) =>
        {
            var request = new ConnectionCommitRequest { ConnHandle = handle };
            return DispatchAsync(isAsync, () => _driver.ConnectionCommit(request), () => _driver.ConnectionCommitAsync(request, token), token);
        }, cancellationToken);

    private Task RollbackCoreAsync(bool isAsync, CancellationToken cancellationToken) =>
        FinishAsync("rollback", (handle, token) =>
        {
            var request = new ConnectionRollbackRequest { ConnHandle = handle };
            return DispatchAsync(isAsync, () => _driver.ConnectionRollback(request), () => _driver.ConnectionRollbackAsync(request, token), token);
        }, cancellationToken);

    private async Task<bool> RollbackOrAbandonCoreAsync(bool isAsync, CancellationToken cancellationToken)
    {
        if (State != TransactionState.Active)
            return false;

        if (_connection.ConnHandle is null)
        {
            Abandon();
            return false;
        }

        try
        {
            await RollbackCoreAsync(isAsync, cancellationToken).ConfigureAwait(false);
            return false;
        }
        catch (Exception ex)
        {
            _mayHoldSessionTransaction = true;
            _logger.LogError(ex, "Rolling back the transaction while releasing it failed; the transaction is abandoned");
            Abandon();
            return true;
        }
    }

    private async Task FinishAsync(string operation, Func<ConnectionHandle, CancellationToken, Task> rpc, CancellationToken cancellationToken)
    {
        if (!TryStartFinishing(out var observed))
        {
            if (observed == TransactionState.Abandoned)
                throw new InvalidOperationException($"The transaction {operation} cannot run because the transaction was abandoned and its outcome is unknown.");

            _logger.LogWarning("The transaction {Operation} was ignored because the transaction is {State}", operation, observed);
            return;
        }

        _logger.LogDebug("Sending a transaction {Operation}", operation);
        try
        {
            var handle = _connection.ConnHandle ?? throw new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);
            await rpc(handle, cancellationToken).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            TransactionStateEnvelope.TryTransition(ref _stateEnvelope, TransactionState.Finishing, TransactionState.Active, out _);
            throw;
        }
        catch (Exception ex)
        {
            TransactionStateEnvelope.TryTransition(ref _stateEnvelope, TransactionState.Finishing, TransactionState.Active, out _);
            throw SnowflakeException.ToCarrier(ex, $"The transaction {operation} failed");
        }

        TransactionStateEnvelope.TryTransition(ref _stateEnvelope, TransactionState.Finishing, TransactionState.Finished, out _);
    }

    private static Task DispatchAsync<T>(bool isAsync, Func<T> sync, Func<Task<T>> async, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (isAsync)
            return async();

        sync();
        return Task.CompletedTask;
    }

    private bool TryStartFinishing(out TransactionState observed) =>
        TransactionStateEnvelope.TryTransition(ref _stateEnvelope, TransactionState.Active, TransactionState.Finishing, out observed);

    private struct TransactionStateEnvelope
    {
        private readonly LockObject _lock = new();
        private TransactionState _state;

        public TransactionStateEnvelope(TransactionState state)
        {
            _state = state;
        }

        public TransactionState State
        {
            get
            {
                lock (_lock)
                    return _state;
            }
        }

        public static void TransitionUnlessFinished(ref TransactionStateEnvelope env, TransactionState to)
        {
            lock (env._lock)
            {
                if (env._state != TransactionState.Finished)
                    env._state = to;
            }
        }

        public static bool TryTransition(ref TransactionStateEnvelope env, TransactionState from, TransactionState to, out TransactionState was)
        {
            lock (env._lock)
            {
                was = env._state;
                if (was != from)
                    return false;

                env._state = to;
                return true;
            }
        }
    }
}
