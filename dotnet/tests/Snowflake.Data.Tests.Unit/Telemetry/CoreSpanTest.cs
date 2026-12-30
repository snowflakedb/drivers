using System.Text.Json;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Tests.Unit.Telemetry;

[Trait("Category", "Unit")]
public sealed class CoreSpanTest
{
    [SnowflakeFact]
    public void ShouldDeserializeCoreSpanPayload()
    {
        const string payload =
            """
            {
              "name": "statement_execute_query",
              "trace_id": "0102030405060708090a0b0c0d0e0f10",
              "start_unix_nanos": 1700000000000000000,
              "end_unix_nanos": 1700000001500000000,
              "status": "error",
              "attributes": { "db.system": "snowflake", "retry_count": 2, "ratio": 0.5, "cached": false },
              "events": [
                { "name": "exception", "time_unix_nanos": 1700000001000000000, "attributes": { "exception.type": "DriverException" } }
              ]
            }
            """;

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Equal("statement_execute_query", span.Name);
        Assert.Equal("0102030405060708090a0b0c0d0e0f10", span.TraceId);
        Assert.Equal(1700000000000000000UL, span.StartUnixNanos);
        Assert.Equal(1700000001500000000UL, span.EndUnixNanos);
        Assert.Equal(CoreSpanStatus.Error, span.Status);
        Assert.Equal("snowflake", span.Attributes!["db.system"].Value);
        Assert.Equal(2L, span.Attributes!["retry_count"].Value);
        Assert.Equal(0.5, span.Attributes!["ratio"].Value);
        Assert.Equal(false, span.Attributes!["cached"].Value);
        var spanEvent = Assert.Single(span.Events!);
        Assert.Equal("exception", spanEvent.Name);
        Assert.Equal(1700000001000000000UL, spanEvent.TimeUnixNanos);
        Assert.Equal("DriverException", spanEvent.Attributes!["exception.type"].Value);
    }

    [SnowflakeTheory]
    [InlineData("unset", nameof(CoreSpanStatus.Unset))]
    [InlineData("ok", nameof(CoreSpanStatus.Ok))]
    [InlineData("error", nameof(CoreSpanStatus.Error))]
    public void ShouldDeserializeLowercaseStatus(string status, string expectedName)
    {
        var payload = $$"""
            { "name": "n", "trace_id": "t", "span_id": "s", "start_unix_nanos": 0, "end_unix_nanos": 0,
              "status": "{{status}}", "attributes": {}, "events": [] }
            """;

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Equal(expectedName, span.Status.ToString());
    }

    [SnowflakeFact]
    public void ShouldKeepNestedAttributeValueAsRawText()
    {
        const string payload =
            """
            { "name": "n", "trace_id": "t", "span_id": "s", "start_unix_nanos": 0, "end_unix_nanos": 0,
              "status": "ok", "attributes": { "nested": { "a": 1 }, "absent": null }, "events": [] }
            """;

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Equal("""{ "a": 1 }""", span.Attributes!["nested"].Value);
        Assert.Equal("null", span.Attributes!["absent"].Value);
    }

    [SnowflakeFact]
    public void ShouldKeepNumbersBeyondInt64AsDoubleAndNegativeNumbersAsLong()
    {
        const string payload =
            """
            { "name": "n", "trace_id": "t", "span_id": "s", "start_unix_nanos": 0, "end_unix_nanos": 0,
              "status": "ok", "attributes": { "big": 18446744073709551615, "negative": -3, "list": [1, "a"] }, "events": [] }
            """;

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Equal(18446744073709551615d, span.Attributes!["big"].Value);
        Assert.Equal(-3L, span.Attributes!["negative"].Value);
        Assert.Equal("""[1, "a"]""", span.Attributes!["list"].Value);
    }

    [SnowflakeFact]
    public void ShouldDeserializeNanosAboveInt64MaxValue()
    {
        const string payload =
            """
            { "name": "n", "trace_id": "t", "span_id": "s",
              "start_unix_nanos": 18446744073709551615, "end_unix_nanos": 9223372036854775808,
              "status": "ok", "attributes": {}, "events": [] }
            """;

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Equal(ulong.MaxValue, span.StartUnixNanos);
        Assert.Equal(9223372036854775808UL, span.EndUnixNanos);
    }

    [SnowflakeFact]
    public void ShouldLeaveOmittedAttributesAndEventsNull()
    {
        const string payload = """{ "name": "n", "status": "ok" }""";

        var span = JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan)!;

        Assert.Null(span.Attributes);
        Assert.Null(span.Events);
    }

    [SnowflakeFact]
    public void ShouldRejectUnknownStatus()
    {
        const string payload = """{ "name": "n", "status": "paused" }""";

        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize(payload, CoreSpanJsonContext.Default.CoreSpan));
    }

    [SnowflakeFact]
    public void ShouldNotSerializeAttributeValues()
    {
        using var stream = new MemoryStream();
        using var writer = new Utf8JsonWriter(stream);

        Assert.Throws<NotSupportedException>(() =>
            new CoreAttributeValueConverter().Write(writer, new CoreAttributeValue("x"), JsonSerializerOptions.Default));
    }
}
