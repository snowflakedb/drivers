using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class BooleanBindMatrixTest : BindMatrixTestBase
{
    public BooleanBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> BooleanOutcomes => new()
    {
        { "AnsiString", "true" },
        { "Binary", Rejected },
        { "Byte", "true" },
        { "Boolean", "true" },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", Rejected },
        { "Decimal", "true" },
        { "Double", "true" },
        { "Guid", Rejected },
        { "Int16", "true" },
        { "Int32", "true" },
        { "Int64", "true" },
        { "Object", Rejected },
        { "SByte", "true" },
        { "Single", "true" },
        { "String", "true" },
        { "Time", Rejected },
        { "UInt16", "true" },
        { "UInt32", "true" },
        { "UInt64", "true" },
        { "VarNumeric", "true" },
        { "AnsiStringFixedLength", "true" },
        { "StringFixedLength", "true" },
        { "Xml", Rejected },
        { "DateTime2", Rejected },
        { "DateTimeOffset", Rejected },
        { "TimeSpan → Time", Rejected },
        { "TimeSpan, no DbType", Rejected },
        { "char[] → String", Rejected },
        { "char[], no DbType", Rejected },
        { "byte[] → String", Rejected },
        { "byte[] → Int32", Rejected },
        { "object → String", Rejected },
        { "object, no DbType", Rejected },
        { "string → Int32", "true" },
        { "int → String", Rejected },
        { "bool → String", "true" },
        { "bool → Int32", Rejected },
        { "DateTime → String", Rejected },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", Rejected },
        { "int, no DbType", "true" },
        { "string, no DbType", "true" },
        { "0 → Int32", "false" },
        { "-1 → Int32", "true" },
        { "int.MaxValue → Int32", "true" },
        { "int.MinValue → Int32", "true" },
        { "long.MaxValue → Int64", "true" },
        { "long.MinValue → Int64", "true" },
        { "0 → Decimal", "false" },
        { "-42.5 → Decimal", "true" },
        { "decimal.MaxValue → Decimal", "true" },
        { "0 → Double", "false" },
        { "-1.5 → Double", "true" },
        { "empty string → String", Rejected },
        { "empty byte[] → Binary", Rejected },
    };

    [SnowflakeTheory]
    [MemberData(nameof(BooleanOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInBooleanAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("BOOLEAN", "BOOLEAN", bindCase, expected, TestContext.Current.CancellationToken);
}
