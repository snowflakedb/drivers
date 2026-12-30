using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[Trait("Category", "Unit")]
public sealed class CoreActivityExporterTest : IDisposable
{
    private const string ExecuteQuerySpan =
        """
        {
          "name": "statement_execute_query",
          "trace_id": "0102030405060708090a0b0c0d0e0f10",
          "start_unix_nanos": 1700000000000000000,
          "end_unix_nanos": 1700000001500000000,
          "status": "ok",
          "attributes": { "db.system": "snowflake", "snowflake.telemetry.id": "7", "retry_count": 2, "cached": true, "ratio": 0.5 },
          "events": [
            { "name": "exception", "time_unix_nanos": 1700000001000000000, "attributes": { "exception.type": "DriverException" } }
          ]
        }
        """;

    private static readonly (LogLevel, string) ReplayFailed = (LogLevel.Debug, "Dropped a core span: replaying it failed");

    private readonly ActivitySource _source = new($"Snowflake.Tests.{Guid.NewGuid():N}");
    private readonly ConcurrentQueue<Activity> _stopped = new();
    private readonly ActivityListener _listener;

    public CoreActivityExporterTest()
    {
        _listener = new ActivityListener
        {
            ShouldListenTo = source => ReferenceEquals(source, _source),
            Sample = (ref ActivityCreationOptions<ActivityContext> _) => ActivitySamplingResult.AllDataAndRecorded,
            ActivityStopped = _stopped.Enqueue,
        };
        ActivitySource.AddActivityListener(_listener);
    }

    [SnowflakeFact]
    public void ShouldReplaySpanAsStoppedActivityWithItsTimingTagsAndEvents()
    {
        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal("statement_execute_query", activity.OperationName);
        Assert.Equal(ActivityKind.Internal, activity.Kind);
        Assert.Equal(new DateTime(2023, 11, 14, 22, 13, 20, DateTimeKind.Utc), activity.StartTimeUtc);
        Assert.Equal(TimeSpan.FromMilliseconds(1500), activity.Duration);
        Assert.Equal(ActivityStatusCode.Ok, activity.Status);
        Assert.Equal(
            [
                new KeyValuePair<string, object?>("cached", true),
                new("db.system", "snowflake"),
                new("ratio", 0.5),
                new("retry_count", 2L),
                new("snowflake.telemetry.id", "7"),
            ],
            activity.TagObjects.OrderBy(tag => tag.Key, StringComparer.Ordinal));
        var spanEvent = Assert.Single(activity.Events);
        Assert.Equal("exception", spanEvent.Name);
        Assert.Equal(TimeSpan.FromSeconds(1), spanEvent.Timestamp - new DateTimeOffset(activity.StartTimeUtc));
        Assert.Equal([new KeyValuePair<string, object?>("exception.type", "DriverException")], spanEvent.Tags);
    }

    [SnowflakeFact]
    public void ShouldReplayErrorStatusWithoutDescription()
    {
        var failedSpan = ExecuteQuerySpan.Replace("\"status\": \"ok\"", "\"status\": \"error\"");

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(failedSpan)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal(ActivityStatusCode.Error, activity.Status);
        Assert.Null(activity.StatusDescription);
    }

    [SnowflakeFact]
    public void ShouldReplayInTheCoreTraceRegardlessOfCurrentActivity()
    {
        using var ambient = new Activity("ambient").Start();

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal("0102030405060708090a0b0c0d0e0f10", activity.TraceId.ToHexString());
        Assert.Null(activity.Parent);
        Assert.Equal(default, activity.ParentSpanId);
    }

    [SnowflakeFact]
    public void ShouldReplayCoreSpanAsRecordedUnderParentBasedSampler()
    {
        using var source = new ActivitySource($"Snowflake.Tests.{Guid.NewGuid():N}");
        var stopped = new ConcurrentQueue<Activity>();
        using var listener = new ActivityListener
        {
            ShouldListenTo = candidate => ReferenceEquals(candidate, source),
            Sample = (ref ActivityCreationOptions<ActivityContext> options) =>
                (options.Parent.TraceFlags & ActivityTraceFlags.Recorded) != 0 ? ActivitySamplingResult.AllDataAndRecorded : ActivitySamplingResult.None,
            ActivityStopped = stopped.Enqueue,
        };
        ActivitySource.AddActivityListener(listener);

        using (var exporter = new CoreActivityExporter(source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        var activity = Assert.Single(stopped);
        Assert.True(activity.Recorded);
        Assert.Equal("0102030405060708090a0b0c0d0e0f10", activity.TraceId.ToHexString());
    }

    [SnowflakeTheory]
    [InlineData(1700000000000000000UL)]
    [InlineData(1700000000000000099UL)]
    [InlineData(1699999999000000000UL)]
    public void ShouldKeepOneTickDurationForSpanEndingWithinOrBeforeItsStartTick(ulong endUnixNanos)
    {
        var span = ExecuteQuerySpan.Replace("\"end_unix_nanos\": 1700000001500000000", $"\"end_unix_nanos\": {endUnixNanos}");

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(span)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal(new DateTime(2023, 11, 14, 22, 13, 20, DateTimeKind.Utc), activity.StartTimeUtc);
        Assert.Equal(TimeSpan.FromTicks(1), activity.Duration);
    }

    [SnowflakeTheory]
    [InlineData("")]
    [InlineData(""", "trace_id": "not-hex" """)]
    public void ShouldReplayAsRootOutsideTheCurrentActivityWhenTheTraceIdIsMissingOrInvalid(string traceIdField)
    {
        var payload =
            $$"""
            { "name": "untraced", "start_unix_nanos": 1700000000000000000, "end_unix_nanos": 1700000001000000000, "status": "ok"{{traceIdField}} }
            """;
        using var ambient = new Activity("ambient").Start();

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(payload)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Null(activity.Parent);
        Assert.Equal(default, activity.ParentSpanId);
        Assert.NotEqual(ambient.TraceId, activity.TraceId);
    }

    [SnowflakeTheory]
    [InlineData(true)]
    [InlineData(false)]
    public void ShouldReplayNextSpanAsRootAfterListenerThrows(bool throwOnStart)
    {
        var thrown = 0;
        void ThrowOnce(Activity _)
        {
            if (Interlocked.Exchange(ref thrown, 1) == 0)
                throw new InvalidOperationException("listener failure");
        }

        using var throwingListener = new ActivityListener
        {
            ShouldListenTo = source => ReferenceEquals(source, _source),
            Sample = (ref ActivityCreationOptions<ActivityContext> _) => ActivitySamplingResult.AllDataAndRecorded,
            ActivityStarted = throwOnStart ? ThrowOnce : null,
            ActivityStopped = throwOnStart ? null : ThrowOnce,
        };
        ActivitySource.AddActivityListener(throwingListener);
        var logger = new RecordingLogger();

        using (var exporter = Exporter(logger))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "throwing"))));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "next"))));
        }

        var next = Assert.Single(_stopped, a => a.OperationName == "next");
        Assert.Null(next.Parent);
        Assert.Equal(default, next.ParentSpanId);
        Assert.Equal([ReplayFailed], logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldKeepReplayingAfterMalformedPayload()
    {
        var logger = new RecordingLogger();
        using (var exporter = Exporter(logger))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes("{ not json")));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        Assert.Equal("statement_execute_query", Assert.Single(_stopped).OperationName);
        Assert.Equal([ReplayFailed], logger.Entries);
    }

    [SnowflakeTheory]
    [InlineData("\"start_unix_nanos\": 1700000000000000000", "\"start_unix_nanos\": \"1700000000000000000\"")]
    [InlineData("\"events\": [", "\"events\": { \"list\": [")]
    [InlineData("\"name\": \"statement_execute_query\"", "\"name\": 42")]
    public void ShouldDropSpanThatDoesNotMatchThePayloadSchemaAndLogIt(string field, string mismatchedField)
    {
        var mismatched = ExecuteQuerySpan.Replace(field, mismatchedField);
        Assert.NotEqual(ExecuteQuerySpan, mismatched);
        var logger = new RecordingLogger();

        using (var exporter = Exporter(logger))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(mismatched)));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "valid"))));
        }

        Assert.Equal("valid", Assert.Single(_stopped).OperationName);
        Assert.Equal([ReplayFailed], logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldLeaveStatusUnsetForUnsetSpan()
    {
        var unsetSpan = ExecuteQuerySpan.Replace("\"status\": \"ok\"", "\"status\": \"unset\"");

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(unsetSpan)));
        }

        Assert.Equal(ActivityStatusCode.Unset, Assert.Single(_stopped).Status);
    }

    [SnowflakeFact]
    public void ShouldReplayEveryEventWithItsOwnTags()
    {
        var span = ExecuteQuerySpan.Replace(
            "\"events\": [",
            "\"events\": [ { \"name\": \"retry\", \"time_unix_nanos\": 1700000000500000000, \"attributes\": { \"attempt\": 2, \"backoff\": 1.5, \"final\": false } },");

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(span)));
        }

        var events = Assert.Single(_stopped).Events.ToList();
        Assert.Equal(["retry", "exception"], events.Select(e => e.Name));
        Assert.Equal(
            [new KeyValuePair<string, object?>("attempt", 2L), new("backoff", 1.5), new("final", false)],
            events[0].Tags);
    }

    [SnowflakeFact]
    public void ShouldDropPayloadWhenSourceHasNoListeners()
    {
        using var unobserved = new ActivitySource($"Snowflake.Tests.{Guid.NewGuid():N}");
        using var exporter = new CoreActivityExporter(unobserved);

        Assert.False(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        Assert.False(exporter.IsConsumerStarted);
    }

    [SnowflakeFact]
    public void ShouldStartConsumerOnlyWithFirstAcceptedPayload()
    {
        using var exporter = new CoreActivityExporter(_source);
        Assert.False(exporter.IsConsumerStarted);

        Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));

        Assert.True(exporter.IsConsumerStarted);
    }

    [SnowflakeFact]
    public void ShouldDisposeWithoutEverStartingConsumer()
    {
        var exporter = new CoreActivityExporter(_source);

        exporter.Dispose();

        Assert.False(exporter.IsConsumerStarted);
    }

    [SnowflakeFact]
    public void ShouldDropPayloadAndLogWarningWhenQueueIsFull()
    {
        var timeout = TimeSpan.FromSeconds(10);
        using var blockFirstReplay = new ManualResetEventSlim();
        using var firstReplayStarted = new ManualResetEventSlim();
        var releasedInTime = true;
        var blockingListener = new ActivityListener
        {
            ShouldListenTo = source => ReferenceEquals(source, _source),
            ActivityStarted = _ =>
            {
                firstReplayStarted.Set();
                releasedInTime &= blockFirstReplay.Wait(timeout);
            },
        };
        ActivitySource.AddActivityListener(blockingListener);
        var logger = new RecordingLogger();
        byte[] Named(string name) => Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", name));

        try
        {
            using var exporter = new CoreActivityExporter(_source, capacity: 1, TimeSpan.FromSeconds(10), logger: logger);
            Assert.True(exporter.TryEnqueue(Named("first")));
            Assert.True(firstReplayStarted.Wait(timeout));
            Assert.True(exporter.TryEnqueue(Named("second")));

            for (var i = 0; i < 2_000; i++)
                Assert.False(exporter.TryEnqueue(Named("dropped")));

            blockFirstReplay.Set();
        }
        finally
        {
            blockFirstReplay.Set();
            blockingListener.Dispose();
        }

        Assert.True(releasedInTime);
        Assert.Equal(["first", "second"], _stopped.Select(a => a.OperationName));
        Assert.Equal(
            [
                (LogLevel.Warning, "Dropped 1 core spans so far: the replay queue is full"),
                (LogLevel.Warning, "Dropped 1000 core spans so far: the replay queue is full"),
                (LogLevel.Warning, "Dropped 2000 core spans so far: the replay queue is full"),
            ],
            logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldDropPayloadSilentlyAfterDispose()
    {
        var logger = new RecordingLogger();
        var exporter = new CoreActivityExporter(_source, 10_000, TimeSpan.FromSeconds(10), logger: logger);
        exporter.Dispose();

        Assert.False(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));

        Assert.Empty(logger.Entries);
        Assert.Empty(_stopped);
    }

    [SnowflakeFact]
    public void ShouldNotLogWhenSourceHasNoListeners()
    {
        using var unobserved = new ActivitySource($"Snowflake.Tests.{Guid.NewGuid():N}");
        var logger = new RecordingLogger();
        using var exporter = new CoreActivityExporter(unobserved, 10_000, TimeSpan.FromSeconds(10), logger: logger);

        Assert.False(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));

        Assert.Empty(logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldSkipNullJsonPayloadWithoutFailing()
    {
        var logger = new RecordingLogger();
        using (var exporter = Exporter(logger))
        {
            Assert.True(exporter.TryEnqueue("null"u8));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        Assert.Equal("statement_execute_query", Assert.Single(_stopped).OperationName);
        Assert.Empty(logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldKeepReplayingAfterEmptyAndInvalidUtf8Payloads()
    {
        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(ReadOnlySpan<byte>.Empty));
            Assert.True(exporter.TryEnqueue([0xFF, 0xFE, 0xFD]));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan)));
        }

        Assert.Equal("statement_execute_query", Assert.Single(_stopped).OperationName);
    }

    [SnowflakeTheory]
    [InlineData("")]
    [InlineData(""", "attributes": null, "events": null""")]
    public void ShouldReplaySpanWithoutAttributesAndEvents(string optionalFields)
    {
        var payload =
            $$"""
            { "name": "minimal", "start_unix_nanos": 1700000000000000000, "end_unix_nanos": 1700000001000000000, "status": "ok"{{optionalFields}} }
            """;

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(payload)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal("minimal", activity.OperationName);
        Assert.Empty(activity.TagObjects);
        Assert.Empty(activity.Events);
        Assert.Equal(TimeSpan.FromSeconds(1), activity.Duration);
    }

    [SnowflakeFact]
    public void ShouldReplayEventWithoutAttributes()
    {
        var payload = ExecuteQuerySpan.Replace(
            "\"attributes\": { \"exception.type\": \"DriverException\" }",
            "\"attributes\": null");

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(payload)));
        }

        var spanEvent = Assert.Single(Assert.Single(_stopped).Events);
        Assert.Equal("exception", spanEvent.Name);
        Assert.Empty(spanEvent.Tags);
    }

    [SnowflakeFact]
    public void ShouldDropSpanWithUnknownStatusAndKeepReplaying()
    {
        var unknownStatus = ExecuteQuerySpan.Replace("\"status\": \"ok\"", "\"status\": \"paused\"");
        var logger = new RecordingLogger();

        using (var exporter = Exporter(logger))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(unknownStatus)));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "valid"))));
        }

        Assert.Equal("valid", Assert.Single(_stopped).OperationName);
        Assert.Equal([ReplayFailed], logger.Entries);
    }

    [SnowflakeFact]
    public void ShouldSkipSpanRejectedBySamplerWithoutFailing()
    {
        using var source = new ActivitySource($"Snowflake.Tests.{Guid.NewGuid():N}");
        var stopped = new ConcurrentQueue<string>();
        using var listener = new ActivityListener
        {
            ShouldListenTo = candidate => ReferenceEquals(candidate, source),
            Sample = (ref ActivityCreationOptions<ActivityContext> options) =>
                options.Name.StartsWith("rejected", StringComparison.Ordinal) ? ActivitySamplingResult.None : ActivitySamplingResult.AllDataAndRecorded,
            ActivityStopped = activity => stopped.Enqueue(activity.OperationName),
        };
        ActivitySource.AddActivityListener(listener);
        var logger = new RecordingLogger();

        using (var exporter = Exporter(logger, source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "rejected"))));
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(ExecuteQuerySpan.Replace("statement_execute_query", "accepted"))));
        }

        Assert.Equal(["accepted"], stopped);
        Assert.Empty(logger.Entries);
    }

    public void Dispose()
    {
        _listener.Dispose();
        _source.Dispose();
    }

    private CoreActivityExporter Exporter(RecordingLogger logger, ActivitySource? source = null) =>
        new(source ?? _source, 10_000, TimeSpan.FromSeconds(10), logger);
}
