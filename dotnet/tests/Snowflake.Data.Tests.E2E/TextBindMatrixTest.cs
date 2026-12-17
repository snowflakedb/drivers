using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class TextBindMatrixTest : BindMatrixTestBase
{
    public TextBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> VarcharOutcomes => new()
    {
        { "AnsiString", "42" },
        { "Binary", Rejected },
        { "Byte", "42" },
        { "Boolean", "true" },
        { "Currency", Rejected },
        { "Date", "2024-01-15" },
        { "DateTime", "2024-01-15 12:34:56.000" },
        { "Decimal", "42.5" },
        { "Double", "1.5" },
        { "Guid", "00112233-4455-6677-8899-aabbccddeeff" },
        { "Int16", "42" },
        { "Int32", "42" },
        { "Int64", "42" },
        { "Object", Rejected },
        { "SByte", "42" },
        { "Single", "1.5" },
        { "String", "42" },
        { "Time", "12:34:56" },
        { "UInt16", "42" },
        { "UInt32", "42" },
        { "UInt64", "42" },
        { "VarNumeric", "42.5" },
        { "AnsiStringFixedLength", "42" },
        { "StringFixedLength", "42" },
        { "Xml", Rejected },
        { "DateTime2", "2024-01-15 12:34:56.000" },
        { "DateTimeOffset", "2024-01-15 12:34:56.000 +0545" },
        { "byte[] → Int32", Rejected },
        { "object, no DbType", Rejected },
        { "string → Int32", "42" },
        { "int → String", "42" },
        { "bool → String", "True" },
        { "bool → Int32", Rejected },
        { "DateTime → String", "01/15/2024 12:34:56" },
        { "DateTimeOffset → String", "01/15/2024 12:34:56 +05:45" },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", "2024-01-15 12:34:56.000" },
        { "int, no DbType", "42" },
        { "string, no DbType", "42" },
        { "0 → Int32", "0" },
        { "-1 → Int32", "-1" },
        { "int.MaxValue → Int32", "2147483647" },
        { "int.MinValue → Int32", "-2147483648" },
        { "long.MaxValue → Int64", "9223372036854775807" },
        { "long.MinValue → Int64", "-9223372036854775808" },
        { "0 → Decimal", "0" },
        { "-42.5 → Decimal", "-42.5" },
        { "decimal.MaxValue → Decimal", "79228162514264337593543950335" },
        { "0 → Double", "0" },
        { "-1.5 → Double", "-1.5" },
        { "empty string → String", "" },
        { "empty byte[] → Binary", Rejected },
    };

    [SnowflakeTheory]
    [MemberData(nameof(VarcharOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInVarcharAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("VARCHAR", "VARCHAR", bindCase, expected, TestContext.Current.CancellationToken);
}
