using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[CollectionDefinition(nameof(CoreActivityExporterIdFormatTestCollection), DisableParallelization = true)]
public sealed class CoreActivityExporterIdFormatTestCollection
{
}

/// <summary>
/// Runs with <see cref="Activity.DefaultIdFormat"/> set to hierarchical, the .NET Framework default, so the fallback
/// trace root is covered on every target framework. The format is process-wide, so the collection runs alone.
/// </summary>
[Collection(nameof(CoreActivityExporterIdFormatTestCollection))]
[Trait("Category", "Unit")]
public sealed class CoreActivityExporterIdFormatTest : IDisposable
{
    private const string CoreTraceId = "0102030405060708090a0b0c0d0e0f10";

    private readonly ActivityIdFormat _originalDefaultIdFormat = Activity.DefaultIdFormat;
    private readonly ActivitySource _source = new($"Snowflake.Tests.{Guid.NewGuid():N}");
    private readonly ConcurrentQueue<Activity> _stopped = new();
    private readonly ActivityListener _listener;

    public CoreActivityExporterIdFormatTest()
    {
        Activity.DefaultIdFormat = ActivityIdFormat.Hierarchical;
        _listener = new ActivityListener
        {
            ShouldListenTo = source => ReferenceEquals(source, _source),
            Sample = (ref ActivityCreationOptions<ActivityContext> _) => ActivitySamplingResult.AllDataAndRecorded,
            ActivityStopped = _stopped.Enqueue,
        };
        ActivitySource.AddActivityListener(_listener);
    }

    [SnowflakeTheory]
    [InlineData("")]
    [InlineData(""", "trace_id": "not-hex" """)]
    public void ShouldReplayAsW3CRootInNewTraceWhenDefaultIdFormatIsHierarchical(string traceFields)
    {
        var payload =
            $$"""
            { "name": "untraced", "start_unix_nanos": 1700000000000000000, "end_unix_nanos": 1700000001000000000, "status": "ok"{{traceFields}} }
            """;

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(payload)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal(ActivityIdFormat.W3C, activity.IdFormat);
        Assert.NotEqual(default, activity.TraceId);
        Assert.NotEqual(CoreTraceId, activity.TraceId.ToHexString());
        Assert.Null(activity.Parent);
        Assert.Equal(default, activity.ParentSpanId);
        Assert.True(activity.Recorded);
    }

    [SnowflakeFact]
    public void ShouldReplayInTheCoreTraceWhenDefaultIdFormatIsHierarchical()
    {
        var payload =
            $$"""
            { "name": "traced", "trace_id": "{{CoreTraceId}}", "start_unix_nanos": 1700000000000000000, "end_unix_nanos": 1700000001000000000, "status": "ok" }
            """;

        using (var exporter = new CoreActivityExporter(_source))
        {
            Assert.True(exporter.TryEnqueue(Encoding.UTF8.GetBytes(payload)));
        }

        var activity = Assert.Single(_stopped);
        Assert.Equal(ActivityIdFormat.W3C, activity.IdFormat);
        Assert.Equal(CoreTraceId, activity.TraceId.ToHexString());
    }

    public void Dispose()
    {
        _listener.Dispose();
        _source.Dispose();
        Activity.DefaultIdFormat = _originalDefaultIdFormat;
    }
}
