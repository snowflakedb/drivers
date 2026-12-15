using Microsoft.CodeAnalysis;

namespace Snowflake.Data.Generators;

/// <summary>The errors <see cref="CoreParamsGenerator"/> reports instead of emitting <c>CoreParams</c>.</summary>
internal static class CoreParamsDiagnostics
{
    /// <summary>The compilation has no <c>dotnet.json</c> additional file, or more than one.</summary>
    internal static readonly DiagnosticDescriptor InputCount = new(
        id: "SFGEN001",
        title: "dotnet.json additional file missing or repeated",
        messageFormat: "Expected exactly one additional file named {0}, found {1}",
        category: Category,
        defaultSeverity: DiagnosticSeverity.Error,
        isEnabledByDefault: true);

    /// <summary><c>dotnet.json</c> is not JSON of the shape <c>sf_params_codegen</c> writes.</summary>
    internal static readonly DiagnosticDescriptor UnreadableInput = new(
        id: "SFGEN002",
        title: "dotnet.json cannot be read",
        messageFormat: "Cannot read {0}: {1}. Regenerate it with the generate-dotnet-param-defs pre-commit hook.",
        category: Category,
        defaultSeverity: DiagnosticSeverity.Error,
        isEnabledByDefault: true);

    /// <summary>A canonical name does not convert to a C# identifier.</summary>
    internal static readonly DiagnosticDescriptor InvalidName = new(
        id: "SFGEN003",
        title: "Canonical name is not a valid field name",
        messageFormat: "Canonical name '{0}' does not convert to a C# identifier",
        category: Category,
        defaultSeverity: DiagnosticSeverity.Error,
        isEnabledByDefault: true);

    /// <summary>Two canonical names convert to the same field name.</summary>
    internal static readonly DiagnosticDescriptor DuplicateField = new(
        id: "SFGEN004",
        title: "Two canonical names share a field name",
        messageFormat: "Canonical names '{0}' and '{1}' both convert to field name {2}",
        category: Category,
        defaultSeverity: DiagnosticSeverity.Error,
        isEnabledByDefault: true);

    private const string Category = "Snowflake.Data.Generators";
}
