extern alias OldDriver;
using System.Data;
using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Binds one parameter value to a single-column table and compares the stored text with the expected text.
/// A case is named after the bound CLR value and DbType, such as "Int32" or "DateTime → String".
/// Expected text <see cref="Rejected"/> means the insert fails with the driver's Snowflake exception.
/// </summary>
[Trait("Category", "Conversion")]
[Trait("Category", "BindMatrix")]
public abstract class BindMatrixTestBase : LiveE2ETestBase
{
    protected const string Rejected = "<rejected>";

    private const string TablePrefix = "DOTNET_TEST_BIND_MATRIX";
    private const string SessionTimeZone = "America/Los_Angeles";

    private static readonly DateTime SampleDateTime = new(2024, 1, 15, 12, 34, 56);
    private static readonly DateTimeOffset SampleOffset = new(2024, 1, 15, 12, 34, 56, TimeSpan.FromMinutes(345));
    private static readonly byte[] SampleBytes = [0xAB, 0x01, 0xFF];

    private static readonly Dictionary<string, BindCase> Cases = BuildCases();

    protected BindMatrixTestBase(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    protected async Task AssertBindOutcomeAsync(string literalKind, string columnType, string caseName, string expected, CancellationToken cancellationToken)
    {
        var bindCase = Cases[caseName];
        var tableName = $"{TablePrefix}_{Guid.NewGuid():N}";
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        await ExecuteAsync(connection, $"ALTER SESSION SET TIMEZONE = '{SessionTimeZone}'", cancellationToken).ConfigureAwait(false);
        await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (val {columnType})", cancellationToken).ConfigureAwait(false);
        var insertText = columnType == "VARIANT"
            ? $"INSERT INTO {tableName} SELECT PARSE_JSON(?)"
            : $"INSERT INTO {tableName} VALUES (?)";
        using var insert = connection.CreateCommand();
        insert.CommandText = insertText;
        var parameter = insert.CreateParameter();
        parameter.ParameterName = "1";
        if (bindCase.DbType is { } dbType)
            parameter.DbType = dbType;
        parameter.Value = bindCase.Value(literalKind);
        insert.Parameters.Add(parameter);

        if (expected == Rejected)
        {
            var thrown = await Assert.ThrowsAnyAsync<DbException>(() => insert.ExecuteNonQueryAsync(cancellationToken)).ConfigureAwait(false);
            AssertSnowflakeDbException(thrown);
            return;
        }

        await insert.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        using var select = connection.CreateCommand();
        select.CommandText = $"SELECT COALESCE(TO_VARCHAR(val), 'NULL') FROM {tableName}";
        using var reader = await select.ExecuteReaderAsync(cancellationToken).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        Assert.Equal(expected, reader.GetString(0));
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
    }

    private static void AssertSnowflakeDbException(DbException thrown)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            Assert.IsType<OldSnowflakeDbException>(thrown);
        else
            Assert.IsAssignableFrom<NewSnowflakeDbException>(thrown);
    }

    private static async Task ExecuteAsync(ISnowflakeDbConnection connection, string commandText, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = commandText;
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
    }

    private static Dictionary<string, BindCase> BuildCases()
    {
        var cases = new Dictionary<string, BindCase>();
        foreach (var dbType in (DbType[])Enum.GetValues(typeof(DbType)))
            cases[dbType.ToString()] = new BindCase(dbType, literalKind => NaturalValue(dbType, literalKind));

        cases["TimeSpan → Time"] = new BindCase(DbType.Time, _ => new TimeSpan(12, 34, 56));
        cases["TimeSpan, no DbType"] = new BindCase(null, _ => new TimeSpan(12, 34, 56));
        cases["char[] → String"] = new BindCase(DbType.String, _ => new[] { 'a', 'b' });
        cases["char[], no DbType"] = new BindCase(null, _ => new[] { 'a', 'b' });
        cases["byte[] → String"] = new BindCase(DbType.String, _ => SampleBytes);
        cases["byte[] → Int32"] = new BindCase(DbType.Int32, _ => SampleBytes);
        cases["object → String"] = new BindCase(DbType.String, _ => new object());
        cases["object, no DbType"] = new BindCase(null, _ => new object());
        cases["string → Int32"] = new BindCase(DbType.Int32, _ => "42");
        cases["int → String"] = new BindCase(DbType.String, _ => 42);
        cases["bool → String"] = new BindCase(DbType.String, _ => true);
        cases["bool → Int32"] = new BindCase(DbType.Int32, _ => true);
        cases["DateTime → String"] = new BindCase(DbType.String, _ => SampleDateTime);
        cases["DateTimeOffset → String"] = new BindCase(DbType.String, _ => SampleOffset);
        cases["DateTimeOffset → DateTime"] = new BindCase(DbType.DateTime, _ => SampleOffset);
        cases["DateTime → DateTimeOffset"] = new BindCase(DbType.DateTimeOffset, _ => SampleDateTime);
        cases["DBNull → String"] = new BindCase(DbType.String, _ => DBNull.Value);
        cases["DateTime, no DbType"] = new BindCase(null, _ => SampleDateTime);
        cases["int, no DbType"] = new BindCase(null, _ => 42);
        cases["string, no DbType"] = new BindCase(null, TextLiteral);
        cases["0 → Int32"] = new BindCase(DbType.Int32, _ => 0);
        cases["-1 → Int32"] = new BindCase(DbType.Int32, _ => -1);
        cases["int.MaxValue → Int32"] = new BindCase(DbType.Int32, _ => int.MaxValue);
        cases["int.MinValue → Int32"] = new BindCase(DbType.Int32, _ => int.MinValue);
        cases["long.MaxValue → Int64"] = new BindCase(DbType.Int64, _ => long.MaxValue);
        cases["long.MinValue → Int64"] = new BindCase(DbType.Int64, _ => long.MinValue);
        cases["0 → Decimal"] = new BindCase(DbType.Decimal, _ => 0m);
        cases["-42.5 → Decimal"] = new BindCase(DbType.Decimal, _ => -42.5m);
        cases["decimal.MaxValue → Decimal"] = new BindCase(DbType.Decimal, _ => decimal.MaxValue);
        cases["0 → Double"] = new BindCase(DbType.Double, _ => 0d);
        cases["-1.5 → Double"] = new BindCase(DbType.Double, _ => -1.5d);
        cases["empty string → String"] = new BindCase(DbType.String, _ => string.Empty);
        cases["empty byte[] → Binary"] = new BindCase(DbType.Binary, _ => Array.Empty<byte>());
        return cases;
    }

    private static object NaturalValue(DbType dbType, string literalKind) => dbType switch
    {
        DbType.Boolean => true,
        DbType.Byte => (byte)42,
        DbType.SByte => (sbyte)42,
        DbType.Int16 => (short)42,
        DbType.UInt16 => (ushort)42,
        DbType.Int32 => 42,
        DbType.UInt32 => 42u,
        DbType.Int64 => 42L,
        DbType.UInt64 => 42UL,
        DbType.Single => 1.5f,
        DbType.Double => 1.5d,
        DbType.Decimal or DbType.Currency or DbType.VarNumeric => 42.5m,
        DbType.Binary => SampleBytes,
        DbType.Guid => new Guid("00112233-4455-6677-8899-aabbccddeeff"),
        DbType.Date or DbType.DateTime or DbType.DateTime2 or DbType.Time => SampleDateTime,
        DbType.DateTimeOffset => SampleOffset,
        _ => TextLiteral(literalKind),
    };

    private static string TextLiteral(string literalKind) => literalKind switch
    {
        "DATE" => "2024-01-15",
        "TIME" => "12:34:56",
        "TIMESTAMP_NTZ" or "TIMESTAMP_LTZ" or "TIMESTAMP_TZ" => "2024-01-15 12:34:56",
        "BINARY" => "AB01FF",
        "BOOLEAN" => "true",
        _ => "42",
    };

    private sealed record BindCase(DbType? DbType, Func<string, object> Value);
}
