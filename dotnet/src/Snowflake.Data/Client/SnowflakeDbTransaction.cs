using System.Data;
using System.Data.Common;
using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Client;

/// <summary>
/// An explicit transaction of one <see cref="SnowflakeDbConnection"/>.
/// </summary>
/// <remarks>
/// Disposing a transaction that is still active rolls it back while the connection is open and abandons it
/// otherwise; dispose never throws.
/// </remarks>
public sealed class SnowflakeDbTransaction : DbTransaction
{
    private readonly SnowflakeDbConnection _connection;
    private readonly ISnowflakeTransaction _inner;
    private readonly ILogger<SnowflakeDbTransaction> _logger = LoggerProvider.GetLogger<SnowflakeDbTransaction>();

    private int _disposed;

    internal SnowflakeDbTransaction(SnowflakeDbConnection connection, ISnowflakeTransaction inner)
    {
        _connection = connection;
        _inner = inner;
    }

    public override IsolationLevel IsolationLevel => _inner.IsolationLevel;

    internal TransactionState State => _inner.State;

    internal bool IsOpen => State is TransactionState.Pending or TransactionState.Active or TransactionState.Finishing;

    protected override DbConnection DbConnection => _connection;

    public override void Commit() =>
        Run(nameof(Commit), TelemetryActivities.TransactionCommit, _inner.Commit);

    public override void Rollback() =>
        Run(nameof(Rollback), TelemetryActivities.TransactionRollback, _inner.Rollback);

#if !NETFRAMEWORK
    public override Task CommitAsync(CancellationToken cancellationToken = default) =>
        RunAsync(nameof(CommitAsync), TelemetryActivities.TransactionCommitAsync, _inner.CommitAsync, cancellationToken);

    public override Task RollbackAsync(CancellationToken cancellationToken = default) =>
        RunAsync(nameof(RollbackAsync), TelemetryActivities.TransactionRollbackAsync, _inner.RollbackAsync, cancellationToken);

    public override async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 0)
            await _inner.RollbackOrAbandonAsync(CancellationToken.None).ConfigureAwait(false);
    }
#endif

    internal void Begin() =>
        Run(nameof(Begin), TelemetryActivities.TransactionBegin, _inner.Begin);

    internal Task BeginAsync(CancellationToken cancellationToken) =>
        RunAsync(nameof(BeginAsync), TelemetryActivities.TransactionBeginAsync, _inner.BeginAsync, cancellationToken);

    internal void Abandon() => _inner.Abandon();

    /// <summary>Rolls back the transaction if it is active and ends it. Never throws.</summary>
    /// <returns>True when the rollback failed, so the session may still hold the transaction.</returns>
    internal bool EndOnConnectionClose()
    {
        var rollbackFailed = _inner.RollbackOrAbandon();
        _inner.Abandon();
        return rollbackFailed;
    }

    /// <summary>Rolls back the transaction if it is active and ends it. Never throws.</summary>
    /// <returns>True when the rollback failed, so the session may still hold the transaction.</returns>
    internal async Task<bool> EndOnConnectionCloseAsync(CancellationToken cancellationToken)
    {
        var rollbackFailed = await _inner.RollbackOrAbandonAsync(cancellationToken).ConfigureAwait(false);
        _inner.Abandon();
        return rollbackFailed;
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing && Interlocked.Exchange(ref _disposed, 1) == 0)
            _inner.RollbackOrAbandon();

        base.Dispose(disposing);
    }

    private void Run(string method, string activityName, Action operation)
    {
        _logger.LogDebug("Executing {Method}", method);
        using var activity = TelemetryStub.StartActivity(activityName);
        try
        {
            operation();
            activity?.SetSuccess();
        }
        catch (Exception ex)
        {
            var publicException = OnFailure(ex, method, activity);
            if (publicException is null)
                throw;

            throw publicException;
        }
    }

    private async Task RunAsync(string method, string activityName, Func<CancellationToken, Task> operation, CancellationToken cancellationToken)
    {
        _logger.LogDebug("Executing {Method}", method);
        using var activity = TelemetryStub.StartActivity(activityName);
        try
        {
            cancellationToken.ThrowIfCancellationRequested();
            await operation(cancellationToken).ConfigureAwait(false);
            activity?.SetSuccess();
        }
        catch (Exception ex)
        {
            var publicException = OnFailure(ex, method, activity);
            if (publicException is null)
                throw;

            throw publicException;
        }
    }

    // Returns the public exception for a carrier, or null when the original exception propagates.
    // A cancellation is recorded on the activity but not logged as a failure.
    private Exception? OnFailure(Exception exception, string method, Activity? activity)
    {
        if (exception is OperationCanceledException)
        {
            activity?.SetException(exception);
            return null;
        }

        if (exception is SnowflakeDriverException { Error: SFError.UNSUPPORTED_FEATURE or SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION })
            _logger.LogWarning(exception, "The transaction {Method} was rejected.", method);
        else
            _logger.LogError(exception, "The transaction {Method} failed to execute.", method);
        var publicException = exception is SnowflakeException carrier ? carrier.ToPublicException() : exception;
        activity?.SetException(publicException);
        return ReferenceEquals(publicException, exception) ? null : publicException;
    }
}
