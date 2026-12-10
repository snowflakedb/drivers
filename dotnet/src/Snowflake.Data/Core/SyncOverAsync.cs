using Snowflake.Data.Client;

namespace Snowflake.Data.Core;

/// <summary>
/// The single place where synchronous ADO.NET entry points block on the asynchronous implementation.
/// Every call into sf_core goes through its asynchronous FFI, because only that path can be
/// interrupted by <see cref="SnowflakeDbCommand.Cancel"/> or a command timeout.
/// </summary>
internal static class SyncOverAsync
{
    /// <summary>
    /// Blocks until <paramref name="task"/> completes and returns its result. A failure is rethrown
    /// as the original exception, not wrapped in an <see cref="AggregateException"/>.
    /// </summary>
    /// <remarks>
    /// Theoretically deadlocks should be virtually impossible because the asynchronous chain never captures a synchronization context
    /// (<c>ConfigureAwait(false)</c> throughout) and sf_core completes its tasks on its own threads.
    /// </remarks>
    internal static T Wait<T>(Task<T> task) =>
        // Sync-over-async: ADO.NET sync contract requires this
        task.GetAwaiter().GetResult();

    /// <summary>Blocks until <paramref name="task"/> completes; a failure is rethrown as the original exception.</summary>
    internal static void Wait(Task task) =>
        // Sync-over-async: ADO.NET sync contract requires this
        task.GetAwaiter().GetResult();

    /// <summary>Blocks until the operation completes. The operation receives a token that is never canceled.</summary>
    internal static void Wait(Func<CancellationToken, Task> operation)
    {
        using var never = new CancellationTokenSource();
        Wait(operation(never.Token));
    }

    /// <summary>Blocks until the operation completes and returns its result. The operation receives a token that is never canceled.</summary>
    internal static T Wait<T>(Func<CancellationToken, Task<T>> operation)
    {
        using var never = new CancellationTokenSource();
        return Wait(operation(never.Token));
    }
}
