using System.Collections.Concurrent;

namespace Snowflake.Data.Telemetry;

/// <summary>
/// Processes items on one dedicated background thread, in the order they were enqueued.
/// Enqueueing never blocks: an item that arrives while the queue is full is dropped.
/// The thread starts with the first enqueued item, and an exception thrown while processing drops only that item and is
/// passed to the failure handler, when one is given.
/// Disposing waits for the queued items up to the dispose timeout, which is unbounded unless given.
/// </summary>
internal sealed class BoundedBackgroundWorker<T> : IDisposable
{
    private readonly BlockingCollection<T> _queue;
    private readonly ProcessItem _process;
    private readonly Action<Exception>? _onFailure;
    private readonly string _threadName;
    private readonly TimeSpan _disposeTimeout;
    private readonly Lazy<Thread> _consumer;
    private int _disposed;

    internal BoundedBackgroundWorker(string threadName, ProcessItem process, int capacity, TimeSpan disposeTimeout, Action<Exception>? onFailure = null)
    {
        _disposeTimeout = disposeTimeout;
        _threadName = threadName;
        _process = process;
        _onFailure = onFailure;
        _queue = new BlockingCollection<T>(new ConcurrentQueue<T>(), capacity);
        _consumer = new Lazy<Thread>(StartConsumer, LazyThreadSafetyMode.ExecutionAndPublication);
    }

    internal delegate void ProcessItem(T item);

    internal bool IsStarted => _consumer.IsValueCreated;

    internal bool IsDisposed => Volatile.Read(ref _disposed) == 1;

    /// <summary>
    /// Stops accepting items and blocks until every queued item has been processed or the dispose timeout elapses.
    /// </summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1)
            return;

        _queue.CompleteAdding();
        if (!_consumer.IsValueCreated || _consumer.Value.Join(_disposeTimeout))
            _queue.Dispose();
    }

    /// <returns><see langword="false"/> when the item was dropped because the queue is full or the worker is disposed.</returns>
    internal bool TryEnqueue(T item)
    {
        if (IsDisposed)
            return false;

        _ = _consumer.Value;
        try
        {
            return _queue.TryAdd(item);
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }

    private Thread StartConsumer()
    {
        var consumer = new Thread(Consume)
        {
            IsBackground = true,
            Name = _threadName,
        };

        // The first item can be enqueued on a caller's thread that has its own Activity.Current; without
        // suppression the consumer would inherit it and parent every activity it starts under it.
        using (ExecutionContext.SuppressFlow())
        {
            consumer.Start();
        }

        return consumer;
    }

    private void Consume()
    {
        try
        {
            foreach (var item in _queue.GetConsumingEnumerable())
            {
                try
                {
                    _process(item);
                }
                catch (Exception e)
                {
                    ReportFailure(e);
                }
            }
        }
        catch (ObjectDisposedException)
        {
            // A concurrent Dispose can run between the disposed check in TryEnqueue and the consumer's start.
        }
    }

    private void ReportFailure(Exception exception)
    {
        try
        {
            _onFailure?.Invoke(exception);
        }
        catch
        {
            // Telemetry is best-effort: a failing handler must not stop the consumer.
        }
    }
}
