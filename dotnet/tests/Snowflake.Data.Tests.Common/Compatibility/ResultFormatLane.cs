namespace Snowflake.Data.Tests.Compatibility;

/// <summary>
/// Whether the current test lane asked for a JSON result via <c>QUERY_RESULT_FORMAT</c>.
/// </summary>
public static class ResultFormatLane
{
    public static bool IsJson =>
        string.Equals(Environment.GetEnvironmentVariable("QUERY_RESULT_FORMAT"), "JSON", StringComparison.OrdinalIgnoreCase);
}
