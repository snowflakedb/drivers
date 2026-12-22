using System.Data;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Interfaces;

/// <summary>
/// Runs the explicit transaction of one connection against sf_core. At most one operation is in flight at a time.
/// Failures are thrown as <see cref="SnowflakeException"/>, which the public transaction converts at its boundary.
/// </summary>
internal interface ISnowflakeTransaction
{
    /// <summary>The isolation level the transaction runs at; <see cref="System.Data.IsolationLevel.Unspecified"/> resolves to read committed.</summary>
    IsolationLevel IsolationLevel { get; }

    /// <summary>Current state of the transaction.</summary>
    TransactionState State { get; }

    /// <summary>
    /// True once a rollback that ends the transaction has failed: the rollback of <see cref="RollbackOrAbandon"/> or
    /// <see cref="RollbackOrAbandonAsync"/>, or the rollback after a <c>BEGIN</c> whose outcome is unknown. The session
    /// may then still hold an open transaction. It never turns false again.
    /// </summary>
    bool MayHoldSessionTransaction { get; }

    /// <summary>Runs <c>BEGIN</c>; the transaction is active once it succeeds and finished once it fails. Throws when the isolation level or the connection state is unsupported.</summary>
    void Begin();

    /// <summary>Runs <c>BEGIN</c>; the transaction is active once it succeeds and finished once it fails. Throws when the isolation level or the connection state is unsupported.</summary>
    Task BeginAsync(CancellationToken cancellationToken);

    /// <summary>Commits an active transaction and logs a warning without sending anything otherwise. The transaction stays active when the commit fails.</summary>
    void Commit();

    /// <summary>Commits an active transaction and logs a warning without sending anything otherwise. The transaction stays active when the commit fails.</summary>
    Task CommitAsync(CancellationToken cancellationToken);

    /// <summary>Rolls back an active transaction and logs a warning without sending anything otherwise. The transaction stays active when the rollback fails.</summary>
    void Rollback();

    /// <summary>Rolls back an active transaction and logs a warning without sending anything otherwise. The transaction stays active when the rollback fails.</summary>
    Task RollbackAsync(CancellationToken cancellationToken);

    /// <summary>
    /// Rolls back an active transaction while the connection is open and abandons it otherwise. Never throws;
    /// the transaction is abandoned when the rollback fails.
    /// </summary>
    /// <returns>True when the rollback failed, so the session may still hold the transaction.</returns>
    bool RollbackOrAbandon();

    /// <summary>
    /// Rolls back an active transaction while the connection is open and abandons it otherwise. Never throws;
    /// the transaction is abandoned when the rollback fails.
    /// </summary>
    /// <returns>True when the rollback failed, so the session may still hold the transaction.</returns>
    Task<bool> RollbackOrAbandonAsync(CancellationToken cancellationToken);

    /// <summary>Marks the transaction finished without sending anything to sf_core.</summary>
    void Abandon();
}
