namespace Snowflake.Data.Tests.E2E;

public static class TestResultFormat
{
    public static string Current { get; } = Environment.GetEnvironmentVariable("QUERY_RESULT_FORMAT") ?? "ARROW";
}
