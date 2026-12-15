using System;
using System.Collections.Generic;
using System.Collections.Immutable;
using System.IO;
using System.Linq;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Text;

namespace Snowflake.Data.Generators;

/// <summary>
/// Emits the private nested class <c>CoreParams</c> of <c>Snowflake.Data.Core.Dsn.DsnParamsRegistry</c>, one field per
/// sf_core parameter the dotnet wrapper can see, from the <c>dotnet.json</c> additional file that <c>sf_params_codegen</c>
/// writes.
/// </summary>
[Generator(LanguageNames.CSharp)]
public sealed class CoreParamsGenerator : IIncrementalGenerator
{
    /// <summary>The file name of the additional file the generator reads.</summary>
    internal const string InputFileName = "dotnet.json";

    /// <summary>The name of the file the generator adds to the compilation.</summary>
    internal const string OutputHintName = "DsnParamsRegistry.CoreParams.g.cs";

    /// <inheritdoc />
    public void Initialize(IncrementalGeneratorInitializationContext context)
    {
        var inputs = context.AdditionalTextsProvider
            .Where(file => string.Equals(Path.GetFileName(file.Path), InputFileName, StringComparison.OrdinalIgnoreCase))
            .Select((file, cancellationToken) => (file.Path, Text: file.GetText(cancellationToken)?.ToString()))
            .Collect();

        context.RegisterSourceOutput(inputs, Emit);
    }

    private static void Emit(SourceProductionContext context, ImmutableArray<(string Path, string? Text)> inputs)
    {
        if (inputs.Length != 1)
        {
            context.ReportDiagnostic(Diagnostic.Create(CoreParamsDiagnostics.InputCount, Location.None, InputFileName, inputs.Length));
            return;
        }

        var (path, text) = inputs[0];
        if (!CoreParamsReader.TryRead(text ?? string.Empty, out var parameters, out var error))
        {
            context.ReportDiagnostic(Diagnostic.Create(CoreParamsDiagnostics.UnreadableInput, Location.None, path, error));
            return;
        }

        var fieldNames = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var parameter in parameters)
        {
            var fieldName = CoreParamsSource.FieldName(parameter.CanonicalName);
            if (fieldName is null)
            {
                context.ReportDiagnostic(Diagnostic.Create(CoreParamsDiagnostics.InvalidName, Location.None, parameter.CanonicalName));
                return;
            }

            if (fieldNames.TryGetValue(fieldName, out var other))
            {
                context.ReportDiagnostic(Diagnostic.Create(CoreParamsDiagnostics.DuplicateField, Location.None, other, parameter.CanonicalName, fieldName));
                return;
            }

            fieldNames.Add(fieldName, parameter.CanonicalName);
        }

        context.AddSource(OutputHintName, SourceText.From(CoreParamsSource.Write(parameters), Encoding.UTF8));
    }
}
