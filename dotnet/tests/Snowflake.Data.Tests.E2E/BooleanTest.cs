using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

public abstract class BooleanTestBase : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    protected BooleanTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: should cast boolean values to appropriate type
    [SnowflakeFact]
    public async Task ShouldCastBooleanValuesToAppropriateTypeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TRUE::BOOLEAN, FALSE::BOOLEAN, TRUE::BOOLEAN" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT TRUE::BOOLEAN, FALSE::BOOLEAN, TRUE::BOOLEAN";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All values should be returned as appropriate type
        Assert.Equal(typeof(bool), reader.GetFieldType(0));
        Assert.Equal(typeof(bool), reader.GetFieldType(1));
        Assert.Equal(typeof(bool), reader.GetFieldType(2));

        // And Values should match [TRUE, FALSE, TRUE]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new bool?[] { true, false, true }, ReadRow(reader));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should select boolean literals
    [SnowflakeFact]
    public async Task ShouldSelectBooleanLiteralsAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TRUE::BOOLEAN, FALSE::BOOLEAN" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT TRUE::BOOLEAN, FALSE::BOOLEAN";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [TRUE, FALSE]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new bool?[] { true, false }, ReadRow(reader));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should handle NULL values from literals for boolean
    [SnowflakeFact]
    public async Task ShouldHandleNullValuesFromLiteralsForBooleanAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT FALSE::BOOLEAN, NULL::BOOLEAN, TRUE::BOOLEAN, NULL::BOOLEAN" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT FALSE::BOOLEAN, NULL::BOOLEAN, TRUE::BOOLEAN, NULL::BOOLEAN";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [FALSE, NULL, TRUE, NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new bool?[] { false, null, true, null }, ReadRow(reader));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should download large result set with multiple chunks from GENERATOR for boolean
    [SnowflakeFact]
    public async Task ShouldDownloadLargeResultSetWithMultipleChunksFromGeneratorForBooleanAsync()
    {
        const int rowCount = 1000000;

        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT (id % 2 = 0)::BOOLEAN FROM <generator>" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT (seq8() % 2 = 0)::BOOLEAN AS val FROM TABLE(GENERATOR(ROWCOUNT => {rowCount})) v";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain 500000 TRUE and 500000 FALSE values
        var (trueCount, falseCount) = await CountAsync(reader, ct).ConfigureAwait(false);
        Assert.Equal(500000, trueCount);
        Assert.Equal(500000, falseCount);
    }

    // Scenario: should select boolean values from table
    [SnowflakeFact]
    public async Task ShouldSelectBooleanValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with columns (BOOLEAN, BOOLEAN, BOOLEAN) exists
        var tableName = $"UD_BOOL_TBL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (col1 BOOLEAN, col2 BOOLEAN, col3 BOOLEAN)", ct).ConfigureAwait(false);

            // And Row (TRUE, FALSE, TRUE) is inserted
            await ExecuteAsync(connection, $"INSERT INTO {tableName} (col1, col2, col3) VALUES (TRUE, FALSE, TRUE)", ct).ConfigureAwait(false);

            // When Query "SELECT * FROM <table>" is executed
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT * FROM {tableName}";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then Result should contain [TRUE, FALSE, TRUE]
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
            Assert.Equal(new bool?[] { true, false, true }, ReadRow(reader));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should handle NULL values from table for boolean
    [SnowflakeFact]
    public async Task ShouldHandleNullValuesFromTableForBooleanAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with BOOLEAN column exists
        var tableName = $"UD_BOOL_NULL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (col BOOLEAN)", ct).ConfigureAwait(false);

            // And Rows [NULL, TRUE, FALSE] are inserted
            await ExecuteAsync(connection, $"INSERT INTO {tableName} (col) VALUES (NULL), (TRUE), (FALSE)", ct).ConfigureAwait(false);

            // When Query "SELECT * FROM <table>" is executed
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT * FROM {tableName} ORDER BY col NULLS FIRST";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then Result should contain [NULL, TRUE, FALSE] in any order
            Assert.Equal(new bool?[] { null, false, true }, await ReadColumnAsync(reader, ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should download large result set with multiple chunks from table for boolean
    [SnowflakeFact]
    public async Task ShouldDownloadLargeResultSetWithMultipleChunksFromTableForBooleanAsync()
    {
        const int rowCount = 1000000;

        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with BOOLEAN column exists with 500000 TRUE and 500000 FALSE values
        var tableName = $"UD_BOOL_LARGE_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (col BOOLEAN)", ct).ConfigureAwait(false);
            await ExecuteAsync(
                connection,
                $"INSERT INTO {tableName} SELECT (seq8() % 2 = 0)::BOOLEAN FROM TABLE(GENERATOR(ROWCOUNT => {rowCount})) v",
                ct).ConfigureAwait(false);

            // When Query "SELECT col FROM <table>" is executed
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT col FROM {tableName}";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then Result should contain 500000 TRUE and 500000 FALSE values
            var (trueCount, falseCount) = await CountAsync(reader, ct).ConfigureAwait(false);
            Assert.Equal(500000, trueCount);
            Assert.Equal(500000, falseCount);
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should select boolean using parameter binding
    [SnowflakeFact]
    public async Task ShouldSelectBooleanUsingParameterBindingAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT ?::BOOLEAN, ?::BOOLEAN, ?::BOOLEAN" is executed with bound boolean values [TRUE, FALSE, TRUE]
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?::BOOLEAN, ?::BOOLEAN, ?::BOOLEAN";
        AddBooleanParameter(cmd, "1", true);
        AddBooleanParameter(cmd, "2", false);
        AddBooleanParameter(cmd, "3", true);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [TRUE, FALSE, TRUE]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new bool?[] { true, false, true }, ReadRow(reader));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should select null boolean using parameter binding
    [SnowflakeFact]
    public async Task ShouldSelectNullBooleanUsingParameterBindingAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT ?::BOOLEAN" is executed with bound NULL value
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?::BOOLEAN";
        AddBooleanParameter(cmd, "1", DBNull.Value);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new bool?[] { null }, ReadRow(reader));
        Assert.Same(DBNull.Value, reader.GetValue(0));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should insert boolean using parameter binding
    [SnowflakeFact]
    public async Task ShouldInsertBooleanUsingParameterBindingAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with BOOLEAN column exists
        var tableName = $"UD_BOOL_BIND_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (col BOOLEAN)", ct).ConfigureAwait(false);

            // When Boolean values [TRUE, FALSE, NULL] are bulk-inserted using multirow binding
            using var insertCmd = connection.CreateCommand();
            insertCmd.CommandText = $"INSERT INTO {tableName} (col) VALUES (?)";
            AddBooleanParameter(insertCmd, "1", new object?[] { true, false, null });
            Assert.Equal(3, await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            // Then SELECT should return the same values in any order
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT col FROM {tableName} ORDER BY col NULLS LAST";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.Equal(new bool?[] { false, true, null }, await ReadColumnAsync(reader, ct).ConfigureAwait(false));
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    private static bool?[] ReadRow(DbDataReader reader)
    {
        var row = new bool?[reader.FieldCount];
        for (var i = 0; i < row.Length; i++)
            row[i] = reader.IsDBNull(i) ? null : Assert.IsType<bool>(reader.GetValue(i));
        return row;
    }

    private static async Task<bool?[]> ReadColumnAsync(DbDataReader reader, CancellationToken ct)
    {
        var values = new List<bool?>();
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
            values.Add(reader.IsDBNull(0) ? null : Assert.IsType<bool>(reader.GetValue(0)));
        return values.ToArray();
    }

    private static async Task<(int TrueCount, int FalseCount)> CountAsync(DbDataReader reader, CancellationToken ct)
    {
        var trueCount = 0;
        var falseCount = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            if (Assert.IsType<bool>(reader.GetValue(0)))
                trueCount++;
            else
                falseCount++;
        }

        return (trueCount, falseCount);
    }

    private static async Task ExecuteAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private static void AddBooleanParameter(DbCommand command, string name, object value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = DbType.Boolean;
        parameter.Value = value;
        command.Parameters.Add(parameter);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BooleanTest : BooleanTestBase
{
    public BooleanTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BooleanOldConversionsTest : BooleanTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public BooleanOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
