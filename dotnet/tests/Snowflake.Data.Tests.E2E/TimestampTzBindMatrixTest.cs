using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class TimestampTzBindMatrixTest : BindMatrixTestBase
{
    public TimestampTzBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> TimestampTzOutcomes => new()
    {
        { "AnsiString", "2024-01-15 12:34:56.000 -0800" },
        { "Binary", Rejected },
        { "Byte", Rejected },
        { "Boolean", Rejected },
        { "Currency", Rejected },
        { "Date", "2024-01-15 00:00:00.000 -0800" },
        { "DateTime", "2024-01-15 12:34:56.000 -0800" },
        { "Decimal", Rejected },
        { "Double", Rejected },
        { "Guid", Rejected },
        { "Int16", Rejected },
        { "Int32", Rejected },
        { "Int64", Rejected },
        { "Object", Rejected },
        { "SByte", Rejected },
        { "Single", Rejected },
        { "String", "2024-01-15 12:34:56.000 -0800" },
        { "Time", Rejected },
        { "UInt16", Rejected },
        { "UInt32", Rejected },
        { "UInt64", Rejected },
        { "VarNumeric", Rejected },
        { "AnsiStringFixedLength", "2024-01-15 12:34:56.000 -0800" },
        { "StringFixedLength", "2024-01-15 12:34:56.000 -0800" },
        { "Xml", Rejected },
        { "DateTime2", "2024-01-15 12:34:56.000 -0800" },
        { "DateTimeOffset", "2024-01-15 12:34:56.000 +0545" },
        { "TimeSpan → Time", Rejected },
        { "TimeSpan, no DbType", Rejected },
        { "char[] → String", Rejected },
        { "char[], no DbType", Rejected },
        { "byte[] → String", Rejected },
        { "byte[] → Int32", Rejected },
        { "object → String", Rejected },
        { "object, no DbType", Rejected },
        { "string → Int32", Rejected },
        { "int → String", "1970-01-01 00:00:42.000 Z" },
        { "bool → String", Rejected },
        { "bool → Int32", Rejected },
        { "DateTime → String", "2024-01-15 12:34:56.000 -0800" },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", "2024-01-15 12:34:56.000 -0800" },
        { "int, no DbType", Rejected },
        { "string, no DbType", "2024-01-15 12:34:56.000 -0800" },
        { "0 → Int32", Rejected },
        { "-1 → Int32", Rejected },
        { "int.MaxValue → Int32", Rejected },
        { "int.MinValue → Int32", Rejected },
        { "long.MaxValue → Int64", Rejected },
        { "long.MinValue → Int64", Rejected },
        { "0 → Decimal", Rejected },
        { "-42.5 → Decimal", Rejected },
        { "decimal.MaxValue → Decimal", Rejected },
        { "0 → Double", Rejected },
        { "-1.5 → Double", Rejected },
        { "empty string → String", Rejected },
        { "empty byte[] → Binary", Rejected },
    };

    [SnowflakeTheory]
    [MemberData(nameof(TimestampTzOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInTimestampTzAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("TIMESTAMP_TZ", "TIMESTAMP_TZ(6)", bindCase, expected, TestContext.Current.CancellationToken);
}
