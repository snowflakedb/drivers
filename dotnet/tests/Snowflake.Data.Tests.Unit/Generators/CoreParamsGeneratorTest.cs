using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Text;
using Snowflake.Data.Generators;

namespace Snowflake.Data.Tests.Unit.Generators;

[Trait("Category", "Unit")]
public sealed class CoreParamsGeneratorTest
{
    private const string Json = """
        {
          "comment": "Auto-generated. DO NOT EDIT.",
          "params": [
            {
              "alternative_names": [],
              "canonical_name": "CLIENT_PREFETCH_THREADS",
              "dotnet_name": "CLIENT_PREFETCH_THREADS",
              "value_type": "int"
            },
            {
              "alternative_names": ["database"],
              "canonical_name": "database",
              "dotnet_name": "DB",
              "value_type": "string"
            },
            {
              "alternative_names": [],
              "canonical_name": "passcodeInPassword",
              "dotnet_name": "PASSCODEINPASSWORD",
              "value_type": "bool"
            },
            {
              "alternative_names": ["workload_identity_impersonation_path", "IMPERSONATION"],
              "canonical_name": "workload_identity_impersonation_path",
              "dotnet_name": "WORKLOAD_IMPERSONATION_PATH",
              "value_type": "string"
            }
          ]
        }
        """;

    static CoreParamsGeneratorTest()
    {
        VerifySourceGenerators.Initialize();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public Task EmitsOneFieldPerEntryAsync() => Verify(Run(("dotnet.json", Json)));

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmitsEmptyNestedClassWithoutEntries()
    {
        var result = Run(("dotnet.json", """{ "comment": "", "params": [] }""")).GetRunResult();

        Assert.Empty(result.Diagnostics);
        Assert.Contains("    private static class CoreParams\n    {\n    }\n", Assert.Single(result.GeneratedTrees).ToString().Replace("\r\n", "\n"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReportsMissingInput()
    {
        var result = Run(("other.json", Json)).GetRunResult();

        AssertSingleError(result, "SFGEN001", "Expected exactly one additional file named dotnet.json, found 0");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReportsRepeatedInput()
    {
        var result = Run(("a/dotnet.json", Json), ("b/dotnet.json", Json)).GetRunResult();

        AssertSingleError(result, "SFGEN001", "Expected exactly one additional file named dotnet.json, found 2");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("not json")]
    [InlineData("[]")]
    [InlineData("""{ "params": {} }""")]
    [InlineData("""{ "params": [{ "canonical_name": "a", "dotnet_name": "A", "value_type": "int" }] }""")]
    [InlineData("""{ "params": [{ "alternative_names": [1], "canonical_name": "a", "dotnet_name": "A", "value_type": "int" }] }""")]
    [InlineData("""{ "params": [{ "alternative_names": [], "canonical_name": "a", "dotnet_name": "A", "value_type": "decimal" }] }""")]
    [InlineData("""{ "params": [{ "alternative_names": [], "canonical_name": "", "dotnet_name": "A", "value_type": "int" }] }""")]
    public void ReportsUnreadableInput(string json)
    {
        var result = Run(("dotnet.json", json)).GetRunResult();

        var diagnostic = Assert.Single(result.Diagnostics);
        Assert.Equal("SFGEN002", diagnostic.Id);
        Assert.Equal(DiagnosticSeverity.Error, diagnostic.Severity);
        Assert.Empty(result.GeneratedTrees);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReportsCanonicalNameThatIsNotAnIdentifier()
    {
        var result = Run(("dotnet.json", Entries(("client.timeout", "CLIENT.TIMEOUT")))).GetRunResult();

        AssertSingleError(result, "SFGEN003", "Canonical name 'client.timeout' does not convert to a C# identifier");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReportsCanonicalNamesSharingFieldName()
    {
        var result = Run(("dotnet.json", Entries(("query_tag", "QUERY_TAG"), ("QUERY_TAG", "QUERYTAG")))).GetRunResult();

        AssertSingleError(result, "SFGEN004", "Canonical names 'query_tag' and 'QUERY_TAG' both convert to field name QueryTag");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("database", "Database")]
    [InlineData("oauth_client_id", "OauthClientId")]
    [InlineData("CLIENT_PREFETCH_THREADS", "ClientPrefetchThreads")]
    [InlineData("passcodeInPassword", "PasscodeInPassword")]
    [InlineData("tls_1_3_only", "Tls13Only")]
    [InlineData("_hidden", null)]
    [InlineData("1st", null)]
    [InlineData("a-b", null)]
    public void FieldNameIsPascalCaseOfCanonicalName(string canonicalName, string? expected)
    {
        Assert.Equal(expected, CoreParamsSource.FieldName(canonicalName));
    }

    private static GeneratorDriver Run(params (string Path, string Text)[] files)
    {
        var compilation = CSharpCompilation.Create(nameof(CoreParamsGeneratorTest));
        GeneratorDriver driver = CSharpGeneratorDriver.Create(
            generators: [new CoreParamsGenerator().AsSourceGenerator()],
            additionalTexts: [.. files.Select(file => (AdditionalText)new InMemoryAdditionalText(file.Path, file.Text))]);

        return driver.RunGenerators(compilation);
    }

    private static string Entries(params (string Canonical, string Dotnet)[] entries)
    {
        var items = entries.Select(entry =>
            $$"""{ "alternative_names": [], "canonical_name": "{{entry.Canonical}}", "dotnet_name": "{{entry.Dotnet}}", "value_type": "string" }""");
        return $$"""{ "comment": "", "params": [{{string.Join(", ", items)}}] }""";
    }

    private static void AssertSingleError(GeneratorDriverRunResult result, string id, string message)
    {
        var diagnostic = Assert.Single(result.Diagnostics);
        Assert.Equal(id, diagnostic.Id);
        Assert.Equal(DiagnosticSeverity.Error, diagnostic.Severity);
        Assert.Equal(message, diagnostic.GetMessage(System.Globalization.CultureInfo.InvariantCulture));
        Assert.Empty(result.GeneratedTrees);
    }

    private sealed class InMemoryAdditionalText : AdditionalText
    {
        private readonly SourceText _text;

        internal InMemoryAdditionalText(string path, string text)
        {
            Path = path;
            _text = SourceText.From(text);
        }

        public override string Path { get; }

        public override SourceText GetText(CancellationToken cancellationToken = default) => _text;
    }
}
