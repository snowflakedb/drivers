using System.Collections.Generic;
using System.Text.Json;

namespace Snowflake.Data.Generators;

/// <summary>An entry of <c>dotnet.json</c>: an sf_core parameter as the dotnet wrapper sees it.</summary>
internal sealed class CoreParamEntry
{
    internal CoreParamEntry(string canonicalName, string dotnetName, IReadOnlyList<string> alternativeNames, string valueType)
    {
        CanonicalName = canonicalName;
        DotnetName = dotnetName;
        AlternativeNames = alternativeNames;
        ValueType = valueType;
    }

    /// <summary>The name sf_core registers the parameter under.</summary>
    internal string CanonicalName { get; }

    /// <summary>The key the dotnet wrapper stores the parameter under.</summary>
    internal string DotnetName { get; }

    /// <summary>The other names sf_core resolves to the parameter for the dotnet wrapper.</summary>
    internal IReadOnlyList<string> AlternativeNames { get; }

    /// <summary>sf_core's value type: <c>string</c>, <c>int</c>, <c>double</c>, <c>bytes</c> or <c>bool</c>.</summary>
    internal string ValueType { get; }
}

/// <summary>Reads the JSON <c>sf_params_codegen</c>'s <c>dotnet_param_defs_export</c> writes.</summary>
internal static class CoreParamsReader
{
    private static readonly HashSet<string> ValueTypes = ["string", "int", "double", "bytes", "bool"];

    /// <summary>Reads the entries of <paramref name="json"/>, in the order given.</summary>
    /// <returns><see langword="false"/>, with <paramref name="error"/> naming what is wrong, when the shape is not the expected one.</returns>
    internal static bool TryRead(string json, out IReadOnlyList<CoreParamEntry> parameters, out string error)
    {
        parameters = [];
        try
        {
            using var document = JsonDocument.Parse(json);
            if (document.RootElement.ValueKind != JsonValueKind.Object
                || !document.RootElement.TryGetProperty("params", out var list)
                || list.ValueKind != JsonValueKind.Array)
            {
                error = "the root is not an object with a \"params\" array";
                return false;
            }

            var read = new List<CoreParamEntry>();
            var index = 0;
            foreach (var item in list.EnumerateArray())
            {
                if (!TryReadEntry(item, out var entry))
                {
                    error = $"entry {index} does not have string canonical_name, dotnet_name and value_type and a string array alternative_names, or names an unknown value_type";
                    return false;
                }

                read.Add(entry);
                index++;
            }

            parameters = read;
            error = string.Empty;
            return true;
        }
        catch (JsonException exception)
        {
            error = exception.Message;
            return false;
        }
    }

    private static bool TryReadEntry(JsonElement item, out CoreParamEntry entry)
    {
        entry = null!;
        if (item.ValueKind != JsonValueKind.Object
            || !TryGetString(item, "canonical_name", out var canonicalName)
            || !TryGetString(item, "dotnet_name", out var dotnetName)
            || !TryGetString(item, "value_type", out var valueType)
            || !ValueTypes.Contains(valueType)
            || !item.TryGetProperty("alternative_names", out var names)
            || names.ValueKind != JsonValueKind.Array)
        {
            return false;
        }

        var alternativeNames = new List<string>();
        foreach (var name in names.EnumerateArray())
        {
            if (name.ValueKind != JsonValueKind.String)
                return false;

            alternativeNames.Add(name.GetString()!);
        }

        entry = new CoreParamEntry(canonicalName, dotnetName, alternativeNames, valueType);
        return true;
    }

    private static bool TryGetString(JsonElement item, string property, out string value)
    {
        value = string.Empty;
        if (!item.TryGetProperty(property, out var element) || element.ValueKind != JsonValueKind.String)
            return false;

        value = element.GetString()!;
        return value.Length != 0;
    }
}
