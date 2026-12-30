using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Interop.Callback;
using Snowflake.Data.Telemetry;
using Snowflake.Data.Tests.Unit.Telemetry;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class SpanCallbackProviderTest : IDisposable
{
    private static readonly TimeSpan Timeout = TimeSpan.FromSeconds(10);

    private readonly string _spanName = $"core_span_{Guid.NewGuid():N}";
    private readonly ConcurrentQueue<Activity> _stopped = new();
    private readonly ActivityListener _listener;

    public SpanCallbackProviderTest()
    {
        _listener = new ActivityListener
        {
            ShouldListenTo = source => source.Name == SnowflakeActivityStarter.CoreActivitySourceName,
            Sample = (ref ActivityCreationOptions<ActivityContext> _) => ActivitySamplingResult.AllDataAndRecorded,
            ActivityStopped = activity =>
            {
                if (activity.OperationName == _spanName)
                    _stopped.Enqueue(activity);
            },
        };
        ActivitySource.AddActivityListener(_listener);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ShouldReplayPayloadAsActivityOnTheCoreSource()
    {
        Send(Span(_spanName));

        var activity = WaitForStoppedActivity();
        Assert.Equal(SnowflakeActivityStarter.CoreActivitySourceName, activity.Source.Name);
        Assert.Equal("0102030405060708090a0b0c0d0e0f10", activity.TraceId.ToHexString());
        Assert.Equal(ActivityStatusCode.Ok, activity.Status);
        Assert.Equal(new DateTime(2023, 11, 14, 22, 13, 20, DateTimeKind.Utc), activity.StartTimeUtc);
        Assert.Equal(TimeSpan.FromSeconds(1), activity.Duration);
    }

    [SnowflakeFact]
    public unsafe void ShouldDropNullPayloadAndLogError()
    {
        var logger = new RecordingLogger();
        var enqueued = new List<int>();

        SpanCallbackProvider.Handle(null, 5, payload => Record(enqueued, payload), logger);

        Assert.Empty(enqueued);
        Assert.Equal(
            [(LogLevel.Error, "Dropped a core span: the span callback received a null payload")],
            logger.Entries);
    }

    [SnowflakeFact]
    public unsafe void ShouldDropPayloadLongerThanIntMaxValueAndLogError()
    {
        Skip.When(!Environment.Is64BitProcess, "a length above int.MaxValue needs a 64-bit nuint");
        var logger = new RecordingLogger();
        var enqueued = new List<int>();
        var payload = Span(_spanName);

        fixed (byte* pointer = payload)
        {
            SpanCallbackProvider.Handle(pointer, (nuint)int.MaxValue + 1, candidate => Record(enqueued, candidate), logger);
        }

        Assert.Empty(enqueued);
        Assert.Equal(
            [(LogLevel.Error, $"Dropped a core span: the span payload of {(nuint)int.MaxValue + 1} bytes exceeds {int.MaxValue} bytes")],
            logger.Entries);
    }

    [SnowflakeFact]
    public unsafe void ShouldPassPayloadOfExactlyIntMaxValueBytesToExporter()
    {
        Skip.When(!Environment.Is64BitProcess, "a length of int.MaxValue needs a 64-bit nuint");
        var logger = new RecordingLogger();
        var enqueued = new List<int>();
        var payload = Span(_spanName);

        // The delegate reads only the length, so the pointer never has to cover int.MaxValue bytes.
        fixed (byte* pointer = payload)
        {
            SpanCallbackProvider.Handle(pointer, (nuint)int.MaxValue, candidate => Record(enqueued, candidate), logger);
        }

        Assert.Equal([int.MaxValue], enqueued);
        Assert.Empty(logger.Entries);
    }

    [SnowflakeFact]
    public unsafe void ShouldNotLetExporterExceptionEscapeTheCallback()
    {
        var logger = new RecordingLogger();
        var payload = Span(_spanName);
        var invoked = false;

        fixed (byte* pointer = payload)
        {
            SpanCallbackProvider.Handle(
                pointer,
                (nuint)payload.Length,
                _ =>
                {
                    invoked = true;
                    throw new InvalidOperationException("boom");
                },
                logger);
        }

        Assert.True(invoked);
        Assert.Empty(logger.Entries);
    }

    public void Dispose() => _listener.Dispose();

    private static byte[] Span(string name) =>
        Encoding.UTF8.GetBytes(
            $$"""
            {
              "name": "{{name}}",
              "trace_id": "0102030405060708090a0b0c0d0e0f10",
              "start_unix_nanos": 1700000000000000000,
              "end_unix_nanos": 1700000001000000000,
              "status": "ok",
              "attributes": {},
              "events": []
            }
            """);

    private static bool Record(List<int> enqueued, ReadOnlySpan<byte> payload)
    {
        enqueued.Add(payload.Length);
        return true;
    }

    private static unsafe void Send(byte[] payload)
    {
        fixed (byte* pointer = payload)
        {
            SpanCallbackProvider.SpanCallback(pointer, (nuint)payload.Length);
        }
    }

    private Activity WaitForStoppedActivity()
    {
        if (!SpinWait.SpinUntil(() => !_stopped.IsEmpty, Timeout))
            throw new TimeoutException($"The core span '{_spanName}' was not replayed in time.");

        return _stopped.First();
    }
}
