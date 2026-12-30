using System.Collections.Concurrent;
using System.Data.Common;
using System.Diagnostics;
using System.Globalization;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Telemetry;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[CollectionDefinition(nameof(CoreActivityTestCollection), DisableParallelization = true)]
public sealed class CoreActivityTestCollection
{
}

[Collection(nameof(CoreActivityTestCollection))]
[Trait("Category", "E2E")]
public sealed class CoreActivityTest : IClassFixture<ITFixture>, IDisposable
{
    private static readonly TimeSpan ClockTolerance = TimeSpan.FromMilliseconds(200);

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;
    private readonly ConcurrentQueue<Activity> _stopped = new();
    private readonly ActivityListener _listener;

    public CoreActivityTest(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
        _listener = new ActivityListener
        {
            ShouldListenTo = source => source.Name == SnowflakeActivityStarter.CoreActivitySourceName,
            Sample = (ref ActivityCreationOptions<ActivityContext> _) => ActivitySamplingResult.AllDataAndRecorded,
            ActivityStopped = _stopped.Enqueue,
        };
        ActivitySource.AddActivityListener(_listener);
    }

    [SnowflakeFact]
    public async Task ShouldReplayCoreExecuteQuerySpanAsActivityAsync()
    {
        Skip.OnOldDriver("BD#core-spans-replayed-as-activities", "only the new driver replays sf_core spans");
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var telemetryId = ((IConnectionHandleWrapper)connection).ConnHandle!.Id.ToString(CultureInfo.InvariantCulture);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT 1";
        var before = DateTime.UtcNow;

        await command.ExecuteScalarAsync(ct).ConfigureAwait(false);

        var after = DateTime.UtcNow;
        var activity = await WaitForStoppedActivityAsync("statement_execute_query", telemetryId, before, ct).ConfigureAwait(false);
        AssertReplayedExecuteQuerySpan(activity, telemetryId, before, after);
    }

    [SnowflakeFact]
    public async Task ShouldReplayCoreExecuteQuerySpanOfFailedQueryWithoutErrorDetailAsync()
    {
        Skip.OnOldDriver("BD#core-spans-replayed-as-activities", "only the new driver replays sf_core spans");
        var ct = TestContext.Current.CancellationToken;
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var telemetryId = ((IConnectionHandleWrapper)connection).ConnHandle!.Id.ToString(CultureInfo.InvariantCulture);
        using var command = connection.CreateCommand();
        var missingTable = $"core_activity_missing_{Guid.NewGuid():N}";
        command.CommandText = $"SELECT * FROM {missingTable}";
        var before = DateTime.UtcNow;

        var exception = await Assert.ThrowsAnyAsync<DbException>(() => command.ExecuteScalarAsync(ct)).ConfigureAwait(false);
        DbExceptionAssert.HasDiagnostics(exception, sqlState: "42S02", errorCode: 2003,
            messageContains: missingTable.ToUpperInvariant());

        var after = DateTime.UtcNow;
        var activity = await WaitForStoppedActivityAsync("statement_execute_query", telemetryId, before, ct).ConfigureAwait(false);
        AssertReplayedExecuteQuerySpan(activity, telemetryId, before, after);
        var replayedText = activity.TagObjects.Select(tag => tag.Value)
            .Concat(activity.Events.SelectMany(e => e.Tags).Select(tag => tag.Value))
            .Append(activity.StatusDescription)
            .Select(value => Convert.ToString(value, CultureInfo.InvariantCulture) ?? "");
        Assert.DoesNotContain(replayedText, text => text.Contains(missingTable, StringComparison.OrdinalIgnoreCase));
    }

    public void Dispose() => _listener.Dispose();

    // sf_core leaves the status of a statement span Unset and records no event on it, also when the statement fails,
    // so the replayed activity carries no SQL text or error message.
    private static void AssertReplayedExecuteQuerySpan(Activity activity, string telemetryId, DateTime before, DateTime after)
    {
        Assert.Equal(SnowflakeActivityStarter.CoreActivitySourceName, activity.Source.Name);
        Assert.Equal(ActivityKind.Internal, activity.Kind);
        Assert.Null(activity.Parent);
        Assert.Equal(default, activity.ParentSpanId);
        Assert.NotEqual(default, activity.TraceId);
        before -= ClockTolerance;
        after += ClockTolerance;
        Assert.InRange(activity.StartTimeUtc, before, after);
        Assert.InRange(activity.StartTimeUtc + activity.Duration, before, after);
        Assert.InRange(activity.Duration, TimeSpan.Zero, after - before);
        Assert.True(activity.Duration > TimeSpan.Zero);
        Assert.Equal(ActivityStatusCode.Unset, activity.Status);
        Assert.Null(activity.StatusDescription);
        Assert.Equal(
            [
                new KeyValuePair<string, object?>("db.system", "snowflake"),
                new KeyValuePair<string, object?>("event_kind", "span"),
                new KeyValuePair<string, object?>("snowflake.telemetry.id", telemetryId),
            ],
            activity.TagObjects.OrderBy(tag => tag.Key, StringComparer.Ordinal));
        Assert.Empty(activity.Events);
    }

    private async Task<Activity> WaitForStoppedActivityAsync(string operationName, string telemetryId, DateTime since, CancellationToken ct)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(10);
        while (DateTime.UtcNow < deadline)
        {
            var match = _stopped.FirstOrDefault(a =>
                a.OperationName == operationName && a.StartTimeUtc >= since - ClockTolerance && Equals(a.GetTagItem("snowflake.telemetry.id"), telemetryId));
            if (match is not null)
                return match;

            await Task.Delay(TimeSpan.FromMilliseconds(50), ct).ConfigureAwait(false);
        }

        throw new TimeoutException(
            $"No '{operationName}' activity of telemetry id {telemetryId} stopped within 10 seconds; stopped: " +
            $"[{string.Join(", ", _stopped.Select(a => $"{a.OperationName}:{a.GetTagItem("snowflake.telemetry.id")}"))}].");
    }
}
