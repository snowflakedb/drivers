using System.Collections.Concurrent;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[Trait("Category", "Unit")]
public sealed class BoundedBackgroundWorkerTest
{
    private static readonly TimeSpan Timeout = TimeSpan.FromSeconds(10);

    [SnowflakeFact]
    public void ShouldProcessItemsInEnqueueOrder()
    {
        var processed = new ConcurrentQueue<int>();
        using (var worker = new BoundedBackgroundWorker<int>("test", processed.Enqueue, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10)))
        {
            for (var i = 0; i < 5; i++)
                Assert.True(worker.TryEnqueue(i));
        }

        Assert.Equal([0, 1, 2, 3, 4], processed);
    }

    [SnowflakeFact]
    public void ShouldNotStartThreadUntilFirstItem()
    {
        using var worker = new BoundedBackgroundWorker<int>("test", _ => { }, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10));

        Assert.False(worker.IsStarted);
    }

    [SnowflakeFact]
    public void ShouldKeepProcessingAfterItemThrows()
    {
        var processed = new ConcurrentQueue<int>();
        using (var worker = new BoundedBackgroundWorker<int>(
            "test",
            item =>
            {
                if (item == 1)
                    throw new InvalidOperationException("boom");
                processed.Enqueue(item);
            },
            capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10)))
        {
            Assert.True(worker.TryEnqueue(1));
            Assert.True(worker.TryEnqueue(2));
        }

        Assert.Equal([2], processed);
    }

    [SnowflakeFact]
    public void ShouldPassProcessingFailureToHandlerAndKeepProcessing()
    {
        var processed = new ConcurrentQueue<int>();
        var failures = new ConcurrentQueue<Exception>();
        var boom = new InvalidOperationException("boom");
        using (var worker = new BoundedBackgroundWorker<int>(
            "test",
            item =>
            {
                if (item == 1)
                    throw boom;
                processed.Enqueue(item);
            },
            capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10), onFailure: failures.Enqueue))
        {
            Assert.True(worker.TryEnqueue(1));
            Assert.True(worker.TryEnqueue(2));
        }

        Assert.Equal([2], processed);
        Assert.Same(boom, Assert.Single(failures));
    }

    [SnowflakeFact]
    public void ShouldKeepProcessingWhenFailureHandlerThrows()
    {
        var processed = new ConcurrentQueue<int>();
        using (var worker = new BoundedBackgroundWorker<int>(
            "test",
            item =>
            {
                if (item == 1)
                    throw new InvalidOperationException("boom");
                processed.Enqueue(item);
            },
            capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10), onFailure: _ => throw new InvalidOperationException("handler")))
        {
            Assert.True(worker.TryEnqueue(1));
            Assert.True(worker.TryEnqueue(2));
        }

        Assert.Equal([2], processed);
    }

    [SnowflakeFact]
    public void ShouldNotThrowWhenDisposeRacesTheFirstEnqueue()
    {
        var unhandled = new ConcurrentQueue<object>();
        UnhandledExceptionEventHandler recordUnhandled = (_, args) => unhandled.Enqueue(args.ExceptionObject);
        AppDomain.CurrentDomain.UnhandledException += recordUnhandled;
        try
        {
            for (var i = 0; i < 500; i++)
            {
                var worker = new BoundedBackgroundWorker<int>("test", _ => { }, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10));
                using var barrier = new Barrier(2);
                var enqueue = Task.Run(() =>
                {
                    barrier.SignalAndWait(Timeout);
                    worker.TryEnqueue(1);
                });
                var dispose = Task.Run(() =>
                {
                    barrier.SignalAndWait(Timeout);
                    worker.Dispose();
                });

                Assert.True(Task.WaitAll([enqueue, dispose], Timeout));
                Assert.False(worker.TryEnqueue(2));
            }
        }
        finally
        {
            AppDomain.CurrentDomain.UnhandledException -= recordUnhandled;
        }

        Assert.Empty(unhandled);
    }

    [SnowflakeFact]
    public void ShouldDropItemWhenQueueIsFull()
    {
        using var release = new ManualResetEventSlim();
        using var firstStarted = new ManualResetEventSlim();
        var processed = new ConcurrentQueue<int>();
        var releasedInTime = true;
        using (var worker = new BoundedBackgroundWorker<int>(
            "test",
            item =>
            {
                firstStarted.Set();
                releasedInTime &= release.Wait(Timeout);
                processed.Enqueue(item);
            },
            capacity: 1, disposeTimeout: TimeSpan.FromSeconds(10)))
        {
            Assert.True(worker.TryEnqueue(1));
            Assert.True(firstStarted.Wait(Timeout));
            Assert.True(worker.TryEnqueue(2));

            Assert.False(worker.TryEnqueue(3));

            release.Set();
        }

        Assert.True(releasedInTime);
        Assert.Equal([1, 2], processed);
    }

    [SnowflakeFact]
    public void ShouldRejectItemsAfterDispose()
    {
        var worker = new BoundedBackgroundWorker<int>("test", _ => { }, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10));
        Assert.True(worker.TryEnqueue(1));
        worker.Dispose();

        Assert.False(worker.TryEnqueue(2));
    }

    [SnowflakeFact]
    public void ShouldAllowDisposingTwice()
    {
        var worker = new BoundedBackgroundWorker<int>("test", _ => { }, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10));
        Assert.True(worker.TryEnqueue(1));
        worker.Dispose();

        worker.Dispose();

        Assert.False(worker.TryEnqueue(2));
    }

    [SnowflakeFact]
    public void ShouldRejectItemsAfterDisposeWithoutStartingThread()
    {
        var processed = new ConcurrentQueue<int>();
        var worker = new BoundedBackgroundWorker<int>("test", processed.Enqueue, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10));
        worker.Dispose();

        Assert.False(worker.TryEnqueue(1));

        Assert.False(worker.IsStarted);
        Assert.Empty(processed);
    }

    [SnowflakeFact]
    public void ShouldRunConsumerAsNamedBackgroundThread()
    {
        using var processed = new ManualResetEventSlim();
        Thread? consumer = null;
        using (var worker = new BoundedBackgroundWorker<int>(
            "test consumer",
            _ =>
            {
                consumer = Thread.CurrentThread;
                processed.Set();
            },
            capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10)))
        {
            Assert.True(worker.TryEnqueue(1));
            Assert.True(processed.Wait(Timeout));

            Assert.NotNull(consumer);
            Assert.NotEqual(Thread.CurrentThread, consumer);
            Assert.True(consumer.IsBackground);
            Assert.Equal("test consumer", consumer.Name);
        }
    }

    [SnowflakeFact]
    public void ShouldStartConsumerWithoutCallerAsyncLocalValues()
    {
        var local = new AsyncLocal<string?> { Value = "caller" };
        var seenByConsumer = "unset";
        using (var worker = new BoundedBackgroundWorker<int>("test", _ => seenByConsumer = local.Value!, capacity: 10, disposeTimeout: TimeSpan.FromSeconds(10)))
        {
            Assert.True(worker.TryEnqueue(1));
        }

        Assert.Null(seenByConsumer);
    }

    [SnowflakeFact]
    public void ShouldProcessEveryAcceptedItemWhenDisposedWhileProducersEnqueue()
    {
        var processed = 0L;
        var accepted = 0L;
        var stop = false;
        var worker = new BoundedBackgroundWorker<int>("test", _ => Interlocked.Increment(ref processed), capacity: 1_000, disposeTimeout: TimeSpan.FromSeconds(10));
        var producers = Enumerable.Range(0, 4)
            .Select(_ => Task.Run(() =>
            {
                while (!Volatile.Read(ref stop))
                {
                    if (worker.TryEnqueue(1))
                        Interlocked.Increment(ref accepted);
                }
            }))
            .ToArray();
        Assert.True(SpinWait.SpinUntil(() => Interlocked.Read(ref accepted) >= 100, Timeout));

        worker.Dispose();
        Volatile.Write(ref stop, true);

        Assert.True(Task.WaitAll(producers, Timeout));
        Assert.Equal(Interlocked.Read(ref accepted), Interlocked.Read(ref processed));
        Assert.False(worker.TryEnqueue(1));
    }

    [SnowflakeFact]
    public void ShouldReturnFromDisposeAfterTimeoutWhenConsumerIsStuck()
    {
        using var release = new ManualResetEventSlim();
        using var started = new ManualResetEventSlim();
        var worker = new BoundedBackgroundWorker<int>(
            "test",
            _ =>
            {
                started.Set();
                release.Wait(TimeSpan.FromSeconds(30));
            },
            capacity: 10,
            disposeTimeout: TimeSpan.FromMilliseconds(100));
        Assert.True(worker.TryEnqueue(1));
        Assert.True(started.Wait(Timeout));

        var stopwatch = System.Diagnostics.Stopwatch.StartNew();
        worker.Dispose();
        stopwatch.Stop();
        release.Set();

        Assert.True(stopwatch.Elapsed < TimeSpan.FromSeconds(2), $"Dispose took {stopwatch.Elapsed}");
        Assert.False(worker.TryEnqueue(2));
    }

    [SnowflakeFact]
    public void ShouldProcessQueuedItemsAfterDisposeTimedOutOnceConsumerIsReleased()
    {
        using var release = new ManualResetEventSlim();
        using var started = new ManualResetEventSlim();
        using var allProcessed = new ManualResetEventSlim();
        var processed = new ConcurrentQueue<int>();
        var worker = new BoundedBackgroundWorker<int>(
            "test",
            item =>
            {
                started.Set();
                release.Wait(Timeout);
                processed.Enqueue(item);
                if (item == 3)
                    allProcessed.Set();
            },
            capacity: 10,
            disposeTimeout: TimeSpan.FromMilliseconds(100));
        Assert.True(worker.TryEnqueue(1));
        Assert.True(started.Wait(Timeout));
        Assert.True(worker.TryEnqueue(2));
        Assert.True(worker.TryEnqueue(3));

        worker.Dispose();
        release.Set();

        Assert.True(allProcessed.Wait(Timeout));
        Assert.Equal([1, 2, 3], processed);
    }
}
