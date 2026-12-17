using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class TimeBindMatrixTest : BindMatrixTestBase
{
    public TimeBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> TimeOutcomes => new()
    {
        { "AnsiString", "12:34:56" },
        { "Binary", Rejected },
        { "Byte", Rejected },
        { "Boolean", Rejected },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", "12:34:56" },
        { "Decimal", Rejected },
        { "Double", Rejected },
        { "Guid", Rejected },
        { "Int16", Rejected },
        { "Int32", Rejected },
        { "Int64", Rejected },
        { "Object", Rejected },
        { "SByte", Rejected },
        { "Single", Rejected },
        { "String", "12:34:56" },
        { "Time", "12:34:56" },
        { "UInt16", Rejected },
        { "UInt32", Rejected },
        { "UInt64", Rejected },
        { "VarNumeric", Rejected },
        { "AnsiStringFixedLength", "12:34:56" },
        { "StringFixedLength", "12:34:56" },
        { "Xml", Rejected },
        { "DateTime2", "12:34:56" },
        { "DateTimeOffset", "12:34:56" },
        { "char[] → String", Rejected },
        { "char[], no DbType", Rejected },
        { "byte[] → String", Rejected },
        { "byte[] → Int32", Rejected },
        { "object → String", Rejected },
        { "object, no DbType", Rejected },
        { "string → Int32", Rejected },
        { "int → String", "00:00:42" },
        { "bool → String", Rejected },
        { "bool → Int32", Rejected },
        { "DateTime → String", Rejected },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", "12:34:56" },
        { "int, no DbType", Rejected },
        { "string, no DbType", "12:34:56" },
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
    [MemberData(nameof(TimeOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInTimeAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("TIME", "TIME(6)", bindCase, expected, TestContext.Current.CancellationToken);
}
