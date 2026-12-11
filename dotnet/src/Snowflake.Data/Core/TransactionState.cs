namespace Snowflake.Data.Core;

/// <summary>The lifecycle of an explicit transaction.</summary>
internal enum TransactionState
{
    /// <summary>Created, with <c>BEGIN</c> not yet succeeded or failed.</summary>
    Pending,

    /// <summary><c>BEGIN</c> succeeded and the transaction has not been committed, rolled back or abandoned.</summary>
    Active,

    /// <summary>A commit or rollback is in flight; it returns the transaction to <see cref="Active"/> when it fails.</summary>
    Finishing,

    /// <summary><c>BEGIN</c> failed, or the transaction was committed or rolled back.</summary>
    Finished,

    /// <summary>
    /// The wrapper stopped tracking the transaction without a confirmed commit or rollback: a rollback on dispose or close
    /// failed, the outcome of <c>BEGIN</c> was unknown, or the connection closed underneath it.
    /// </summary>
    Abandoned,
}
