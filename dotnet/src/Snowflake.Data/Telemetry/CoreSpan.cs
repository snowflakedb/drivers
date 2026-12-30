using System.Text.Json;
using System.Text.Json.Serialization;

namespace Snowflake.Data.Telemetry;

internal enum CoreSpanStatus
{
    Unset,
    Ok,
    Error,
}

/// <summary>
/// One span or event attribute. sf_core sends strings, booleans, 64-bit integers and doubles; integers stay <see cref="long"/>. Any other JSON value is kept as its raw text so one odd attribute does not drop the span.
/// </summary>
[JsonConverter(typeof(CoreAttributeValueConverter))]
internal readonly record struct CoreAttributeValue(object Value);

/// <summary>
/// A span ended inside sf_core, as delivered by its span callback. Field names follow the snake_case JSON payload.
/// A payload that omits the attributes or events deserializes to <see langword="null"/> for them.
/// </summary>
internal sealed record CoreSpan(
    string Name,
    string TraceId,
    ulong StartUnixNanos,
    ulong EndUnixNanos,
    CoreSpanStatus Status,
    Dictionary<string, CoreAttributeValue>? Attributes,
    List<CoreSpanEvent>? Events);

internal sealed record CoreSpanEvent(
    string Name,
    ulong TimeUnixNanos,
    Dictionary<string, CoreAttributeValue>? Attributes);

internal sealed class CoreAttributeValueConverter : JsonConverter<CoreAttributeValue>
{
    public override CoreAttributeValue Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options) =>
        reader.TokenType switch
        {
            JsonTokenType.String => new(reader.GetString()!),
            JsonTokenType.True => new(true),
            JsonTokenType.False => new(false),
            JsonTokenType.Number when reader.TryGetInt64(out var integer) => new(integer),
            JsonTokenType.Number => new(reader.GetDouble()),
            _ => new(JsonElement.ParseValue(ref reader).GetRawText()),
        };

    public override void Write(Utf8JsonWriter writer, CoreAttributeValue value, JsonSerializerOptions options) =>
        throw new NotSupportedException("Core span attributes are only read.");
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.SnakeCaseLower, UseStringEnumConverter = true)]
[JsonSerializable(typeof(CoreSpan))]
internal sealed partial class CoreSpanJsonContext : JsonSerializerContext
{
}
