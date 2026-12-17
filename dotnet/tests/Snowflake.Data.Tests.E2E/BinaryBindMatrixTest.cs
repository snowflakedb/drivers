using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class BinaryBindMatrixTest : BindMatrixTestBase
{
    public BinaryBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> BinaryOutcomes => new()
    {
        { "AnsiString", "AB01FF" },
        { "Binary", "AB01FF" },
        { "Byte", Rejected },
        { "Boolean", Rejected },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", Rejected },
        { "Decimal", Rejected },
        { "Double", Rejected },
        { "Guid", Rejected },
        { "Int16", Rejected },
        { "Int32", Rejected },
        { "Int64", Rejected },
        { "Object", Rejected },
        { "SByte", Rejected },
        { "Single", Rejected },
        { "String", "AB01FF" },
        { "Time", Rejected },
        { "UInt16", Rejected },
        { "UInt32", Rejected },
        { "UInt64", Rejected },
        { "VarNumeric", Rejected },
        { "AnsiStringFixedLength", "AB01FF" },
        { "StringFixedLength", "AB01FF" },
        { "Xml", Rejected },
        { "DateTime2", Rejected },
        { "DateTimeOffset", Rejected },
        { "TimeSpan → Time", Rejected },
        { "TimeSpan, no DbType", Rejected },
        { "byte[] → String", Rejected },
        { "byte[] → Int32", Rejected },
        { "object → String", Rejected },
        { "object, no DbType", Rejected },
        { "string → Int32", Rejected },
        { "int → String", "42" },
        { "bool → String", Rejected },
        { "bool → Int32", Rejected },
        { "DateTime → String", Rejected },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", Rejected },
        { "int, no DbType", Rejected },
        { "string, no DbType", "AB01FF" },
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
        { "empty string → String", "" },
        { "empty byte[] → Binary", "" },
    };

    [SnowflakeTheory]
    [MemberData(nameof(BinaryOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInBinaryAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("BINARY", "BINARY", bindCase, expected, TestContext.Current.CancellationToken);
}
