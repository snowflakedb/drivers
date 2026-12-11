using System.Text.Json;

namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// Writes parameter bindings as the UTF-8 JSON <c>bindings</c> object of a Snowflake query request.
/// </summary>
/// <remarks>
/// The object has one member per parameter name, <c>{"type": "&lt;SFDataType&gt;", "value": "&lt;text&gt;"}</c>, with a
/// JSON null value for a null or <see cref="DBNull"/> parameter. The value of an array binding is a JSON array of the
/// element texts, and the type of an empty array binding is an empty string.
/// </remarks>
internal static class ParameterBindingsSerializer
{
    internal static byte[] Serialize(ParameterBindings bindings)
    {
        using var stream = new MemoryStream();
        using (var writer = new Utf8JsonWriter(stream))
        {
            writer.WriteStartObject();
            foreach (var binding in bindings.ByName)
            {
                writer.WriteStartObject(binding.Key);
                writer.WriteString("type", binding.Value.Type?.ToString() ?? string.Empty);
                WriteValue(writer, binding.Value);
                writer.WriteEndObject();
            }

            writer.WriteEndObject();
        }

        return stream.ToArray();
    }

    private static void WriteValue(Utf8JsonWriter writer, ParameterBinding binding)
    {
        if (binding.ArrayTexts is null)
        {
            writer.WriteString("value", binding.Text);
            return;
        }

        writer.WriteStartArray("value");
        foreach (var text in binding.ArrayTexts)
            writer.WriteStringValue(text);

        writer.WriteEndArray();
    }
}
