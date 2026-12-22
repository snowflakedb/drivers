using System.Text.Json;
using static Snowflake.Data.Tests.E2E.AuthenticationTestSupport;

namespace Snowflake.Data.Tests.Wiremock;

[Trait("Category", "Wiremock")]
public sealed class QueryRequestWiremockTest
{
    private const string Sql = "SELECT 1 AS SCHEMA_VALUE";
    private readonly ITestOutputHelper _output;

    public QueryRequestWiremockTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeTheory]
    [InlineData(CommandBehavior.SchemaOnly, false, true)]
    [InlineData(CommandBehavior.SchemaOnly, true, true)]
    [InlineData(CommandBehavior.SchemaOnly | CommandBehavior.KeyInfo, false, true)]
    [InlineData(CommandBehavior.SchemaOnly | CommandBehavior.KeyInfo, true, true)]
    [InlineData(CommandBehavior.Default, false, false)]
    [InlineData(CommandBehavior.Default, true, false)]
    public async Task ShouldSendDescribeOnlyOnlyForSchemaOnlyBehaviorAsync(
        CommandBehavior behavior, bool useAsync, bool expectedDescribeOnly)
    {
        var ct = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(
            ct,
            "auth/login_success_any.json",
            "session/logout_success.json",
            "query/describe_only_select_schema_value.json").ConfigureAwait(false);
        using var connection = CreateConnection(
            _output, E2EWiremock.BuildHttpConnectionString(wiremock, "poolingEnabled=false"));
        await connection.OpenAsync(ct).ConfigureAwait(false);

        using var command = connection.CreateCommand();
        command.CommandText = Sql;
        using var reader = useAsync
            ? await command.ExecuteReaderAsync(behavior, ct).ConfigureAwait(false)
            : command.ExecuteReader(behavior);

        var query = await GetSingleQueryRequestAsync(wiremock, Sql, ct).ConfigureAwait(false);
        var describeOnly = query.TryGetProperty("describeOnly", out var flag) ? flag.ValueKind : JsonValueKind.Undefined;
        if (expectedDescribeOnly)
            Assert.Equal(JsonValueKind.True, describeOnly);
        else
            Assert.Contains(describeOnly, new[] { JsonValueKind.False, JsonValueKind.Undefined });

        Assert.Equal(1, reader.FieldCount);
        Assert.Equal("SCHEMA_VALUE", reader.GetName(0));
        if (!expectedDescribeOnly)
        {
            Assert.True(reader.Read());
            Assert.Equal(1, reader.GetInt32(0));
        }
        Assert.False(reader.Read());
    }

    private static async Task<JsonElement> GetSingleQueryRequestAsync(
        WiremockClient wiremock,
        string sqlText,
        CancellationToken cancellationToken)
    {
        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, cancellationToken).ConfigureAwait(false);
        var query = Assert.Single(requests, request => request.Method == "POST"
                                                       && request.Url.StartsWith("/queries/v1/query-request", StringComparison.Ordinal)
                                                       && IsQueryFor(request.Body, sqlText));
        using var document = JsonDocument.Parse(query.Body);
        return document.RootElement.Clone();
    }

    private static bool IsQueryFor(string body, string sqlText)
    {
        if (string.IsNullOrEmpty(body))
            return false;
        try
        {
            using var document = JsonDocument.Parse(body);
            return document.RootElement.ValueKind == JsonValueKind.Object
                   && document.RootElement.TryGetProperty("sqlText", out var sql)
                   && sql.ValueKind == JsonValueKind.String
                   && sql.GetString() == sqlText;
        }
        catch (JsonException)
        {
            return false;
        }
    }
}
