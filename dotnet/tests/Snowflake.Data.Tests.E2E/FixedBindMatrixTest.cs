using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

public sealed class FixedBindMatrixTest : BindMatrixTestBase
{
    public FixedBindMatrixTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string> NumberOutcomes => new()
    {
        { "AnsiString", "42" },
        { "Binary", Rejected },
        { "Byte", "42" },
        { "Boolean", Rejected },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", Rejected },
        { "Decimal", "43" },
        { "Double", "2" },
        { "Guid", Rejected },
        { "Int16", "42" },
        { "Int32", "42" },
        { "Int64", "42" },
        { "Object", Rejected },
        { "SByte", "42" },
        { "Single", "2" },
        { "String", "42" },
        { "Time", Rejected },
        { "UInt16", "42" },
        { "UInt32", "42" },
        { "UInt64", "42" },
        { "VarNumeric", "43" },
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
        { "bool → String", Rejected },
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
        { "-42.5 → Decimal", "-43" },
        { "decimal.MaxValue → Decimal", "79228162514264337593543950335" },
        { "0 → Double", "0" },
        { "-1.5 → Double", "-2" },
        { "empty string → String", Rejected },
        { "empty byte[] → Binary", Rejected },
    };

    public static TheoryData<string, string> ScaledNumberOutcomes => new()
    {
        { "AnsiString", "42.00" },
        { "Binary", Rejected },
        { "Byte", "42.00" },
        { "Boolean", Rejected },
        { "Currency", Rejected },
        { "Date", Rejected },
        { "DateTime", Rejected },
        { "Decimal", "42.50" },
        { "Double", "1.50" },
        { "Guid", Rejected },
        { "Int16", "42.00" },
        { "Int32", "42.00" },
        { "Int64", "42.00" },
        { "Object", Rejected },
        { "SByte", "42.00" },
        { "Single", "1.50" },
        { "String", "42.00" },
        { "Time", Rejected },
        { "UInt16", "42.00" },
        { "UInt32", "42.00" },
        { "UInt64", "42.00" },
        { "VarNumeric", "42.50" },
        { "AnsiStringFixedLength", "42.00" },
        { "StringFixedLength", "42.00" },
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
        { "string → Int32", "42.00" },
        { "int → String", "42.00" },
        { "bool → String", Rejected },
        { "bool → Int32", Rejected },
        { "DateTime → String", Rejected },
        { "DateTimeOffset → String", Rejected },
        { "DateTimeOffset → DateTime", Rejected },
        { "DateTime → DateTimeOffset", Rejected },
        { "DBNull → String", "NULL" },
        { "DateTime, no DbType", Rejected },
        { "int, no DbType", "42.00" },
        { "string, no DbType", "42.00" },
        { "0 → Int32", "0.00" },
        { "-1 → Int32", "-1.00" },
        { "int.MaxValue → Int32", Rejected },
        { "int.MinValue → Int32", Rejected },
        { "long.MaxValue → Int64", Rejected },
        { "long.MinValue → Int64", Rejected },
        { "0 → Decimal", "0.00" },
        { "-42.5 → Decimal", "-42.50" },
        { "decimal.MaxValue → Decimal", Rejected },
        { "0 → Double", "0.00" },
        { "-1.5 → Double", "-1.50" },
        { "empty string → String", Rejected },
        { "empty byte[] → Binary", Rejected },
    };

    [SnowflakeTheory]
    [MemberData(nameof(NumberOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInNumberAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("NUMBER", "NUMBER(38,0)", bindCase, expected, TestContext.Current.CancellationToken);

    [SnowflakeTheory]
    [MemberData(nameof(ScaledNumberOutcomes))]
    public Task ShouldStoreOrRejectBoundValueInScaledNumberAsync(string bindCase, string expected) =>
        AssertBindOutcomeAsync("NUMBER", "NUMBER(10,2)", bindCase, expected, TestContext.Current.CancellationToken);
}
