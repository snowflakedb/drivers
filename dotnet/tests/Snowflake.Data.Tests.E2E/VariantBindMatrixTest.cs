using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class VariantBindMatrixTest : BindMatrixTestBase
{
    public VariantBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> VariantOutcomes => new()
    {
        { "AnsiString", "42" },
        { "Binary", Rejected },
        { "Byte", "42" },
        { "Boolean", "true" },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", Rejected },
        { "Decimal", "42.5" },
        { "Double", "1.5" },
        { "Guid", Rejected },
        { "Int16", "42" },
        { "Int32", "42" },
        { "Int64", "42" },
        { "Object", Rejected },
        { "SByte", "42" },
        { "Single", "1.5" },
        { "String", "42" },
        { "Time", Rejected },
        { "UInt16", "42" },
        { "UInt32", "42" },
        { "UInt64", "42" },
        { "VarNumeric", "42.5" },
        { "AnsiStringFixedLength", "42" },
        { "StringFixedLength", "42" },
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
        { "string → Int32", "42" },
        { "int → String", "42" },
        { "bool → String", "true" },
        { "bool → Int32", Rejected },
        { "DateTime → String", Rejected },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", Rejected },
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
        { "empty string → String", "NULL" },
        { "empty byte[] → Binary", Rejected },
    };

    [SnowflakeTheory]
    [MemberData(nameof(VariantOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInVariantAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("VARIANT", "VARIANT", bindCase, expected, TestContext.Current.CancellationToken);
}
