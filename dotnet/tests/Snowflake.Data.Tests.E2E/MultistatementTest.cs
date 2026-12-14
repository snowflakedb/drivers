using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "Conversion")]
[Trait("Category", "Multistatement")]
public sealed class MultistatementTest : LiveE2ETestBase
{
    private const string MultiStatementCount = "MULTI_STATEMENT_COUNT";

    public MultistatementTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    // Scenario: should execute multiple SELECT statements
    [SnowflakeFact]
    public async Task ShouldExecuteMultipleSELECTStatementsAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement query with 3 SELECTs is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1 AS a; SELECT 2 AS b; SELECT 3 AS c";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 3);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var results = new List<(string Name, int Value)>();
        do
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            results.Add((reader.GetName(0), reader.GetInt32(0)));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        while (await reader.NextResultAsync(ct).ConfigureAwait(false));

        // Then 3 result sets are returned
        Assert.Equal(3, results.Count);

        // And each result set contains correct data
        Assert.Equal([("A", 1), ("B", 2), ("C", 3)], results);
    }

    // Scenario: should execute multiple DML statements
    [SnowflakeFact]
    public async Task ShouldExecuteMultipleDMLStatementsAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement query with CREATE TABLE, INSERT, and DROP is executed
        var tableName = UniqueName("MS_DML");
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"CREATE OR REPLACE TEMPORARY TABLE {tableName} (id INT); " +
                          $"INSERT INTO {tableName} VALUES (1), (2), (3); " +
                          $"DROP TABLE {tableName}";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 3);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var updateCounts = new List<int>();
        do
        {
            updateCounts.Add(reader.RecordsAffected);
        }
        while (await reader.NextResultAsync(ct).ConfigureAwait(false));

        // Then 3 result sets are returned
        var noResultCount = BehaviorDifference.OldDriverOnly("BD#no-result-statements-records-affected-minus-one") ? 0 : -1;
        Assert.Equal([noResultCount, 3, noResultCount], updateCounts);
    }

    // Scenario: should execute mixed statement types
    [SnowflakeFact]
    public async Task ShouldExecuteMixedStatementTypesAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement query with various types is executed
        var tableName = UniqueName("MS_MIXED");
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "ALTER SESSION SET TIMEZONE = 'UTC'; " +
                          $"CREATE OR REPLACE TEMPORARY TABLE {tableName} (val VARCHAR); " +
                          $"INSERT INTO {tableName} VALUES ('hello'); " +
                          $"SELECT val FROM {tableName}; " +
                          $"DROP TABLE {tableName}";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 5);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        const int InsertIndex = 2;
        const int SelectIndex = 3;
        var resultSetCount = 0;
        var insertCount = -1;
        string? selected = null;
        do
        {
            if (resultSetCount == InsertIndex)
            {
                insertCount = reader.RecordsAffected;
            }
            else if (resultSetCount == SelectIndex)
            {
                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                selected = reader.GetString(0);
                Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
            }

            resultSetCount++;
        }
        while (await reader.NextResultAsync(ct).ConfigureAwait(false));

        // Then 5 result sets are returned
        Assert.Equal(5, resultSetCount);
        Assert.Equal(1, insertCount);

        // And the SELECT result contains expected data
        Assert.Equal("hello", selected);
    }

    // Scenario: should fail when multistatement SQL is sent without multi_statement_count
    [SnowflakeFact]
    public async Task ShouldFailWhenMultistatementSQLIsSentWithoutMultiStatementCountAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement SQL is executed without configuring multi_statement_count
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1; SELECT 2";
        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);

        // Then an error is returned indicating multi-statement is not enabled
        MultiStatementErrorAssert.CountMismatch(thrown);
    }

    // Scenario: should fail when multi_statement_count does not match actual statement count
    [SnowflakeFact]
    public async Task ShouldFailWhenMultiStatementCountDoesNotMatchActualStatementCountAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Single SELECT is executed with multi_statement_count set to 3
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 3);
        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);

        // Then an error is returned indicating statement count mismatch
        MultiStatementErrorAssert.CountMismatch(thrown);
    }

    // Scenario: should not persist num_statements across executes
    [SnowflakeFact]
    public async Task ShouldNotPersistNumStatementsAcrossExecutesAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When A multistatement query with num_statements=3 is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1; SELECT 2; SELECT 3";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 3);
        using (var multiReader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false))
        {
            while (await multiReader.NextResultAsync(ct).ConfigureAwait(false))
            {
            }
        }

        // And On the same client, a single-statement query is executed
        cmd.Parameters.Clear();
        cmd.CommandText = "SELECT 42";
        using var singleReader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then The single SELECT returns its row cleanly
        Assert.True(await singleReader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(42, singleReader.GetInt32(0));
        Assert.False(await singleReader.ReadAsync(ct).ConfigureAwait(false));
        Assert.False(await singleReader.NextResultAsync(ct).ConfigureAwait(false));
    }

    // Scenario: should fail when multistatement query has too few parameters
    [SnowflakeFact]
    public async Task ShouldFailWhenMultistatementQueryHasTooFewParametersAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement SELECT requires 3 parameters but only 1 is bound
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?; SELECT ?, ?";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 2);
        AddParameter(cmd, "1", DbType.Int32, 10);
        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);

        // Then an error is returned indicating parameter count mismatch
        MultiStatementErrorAssert.BindVariableNotSet(thrown);
    }

    // Scenario: should fail when NULL positional parameters are used in multistatement query
    [SnowflakeFact]
    public async Task ShouldFailWhenNULLPositionalParametersAreUsedInMultistatementQueryAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement SELECT is executed with NULL positional parameters
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?; SELECT ?, ?";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 2);
        AddParameter(cmd, "1", DbType.Int32, DBNull.Value);
        AddParameter(cmd, "2", DbType.Int32, 10);
        AddParameter(cmd, "3", DbType.Int32, DBNull.Value);
        var thrown = await Assert.ThrowsAnyAsync<DbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);

        // Then an error is returned indicating NULL bindings are not supported
        MultiStatementErrorAssert.BindVariableNotSet(thrown);
    }

    // Scenario: should execute multistatement DML with positional parameters
    [SnowflakeFact]
    public async Task ShouldExecuteMultistatementDMLWithPositionalParametersAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // And A temporary table with column (id NUMBER) exists
        var tableName = UniqueName("MS_PARAM_DML");
        using (var createCmd = connection.CreateCommand())
        {
            createCmd.CommandText = $"CREATE OR REPLACE TEMPORARY TABLE {tableName} (id NUMBER)";
            await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }

        // When Multistatement INSERT chain is executed with 3 positional parameters
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"INSERT INTO {tableName} VALUES (?); INSERT INTO {tableName} VALUES (?), (?)";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 2);
        AddParameter(cmd, "1", DbType.Int32, 10);
        AddParameter(cmd, "2", DbType.Int32, 20);
        AddParameter(cmd, "3", DbType.Int32, 30);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var updateCounts = new List<int> { reader.RecordsAffected };
        while (await reader.NextResultAsync(ct).ConfigureAwait(false))
            updateCounts.Add(reader.RecordsAffected);

        // Then 2 result sets are returned
        Assert.Equal(2, updateCounts.Count);

        // And the first result set reports update count 1
        Assert.Equal(1, updateCounts[0]);

        // And the second result set reports update count 2
        Assert.Equal(2, updateCounts[1]);

        // And the table contains rows [10, 20, 30]
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT id FROM {tableName} ORDER BY id";
        using var selectReader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var rows = new List<int>();
        while (await selectReader.ReadAsync(ct).ConfigureAwait(false))
            rows.Add(selectReader.GetInt32(0));
        Assert.Equal([10, 20, 30], rows);
    }

    // Scenario: should execute multistatement SELECT with positional parameters
    [SnowflakeFact]
    public async Task ShouldExecuteMultistatementSELECTWithPositionalParametersAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        // When Multistatement SELECT chain is executed with 6 positional parameters
        using var cmd = connection.CreateCommand();
        // TODO(SNOW-4483010): remove ::NUMBER casts once the REAL result-set converter is implemented.
        cmd.CommandText = "SELECT ?::NUMBER; SELECT ?::NUMBER, ?::NUMBER; SELECT ?::NUMBER, ?::NUMBER, ?::NUMBER";
        AddParameter(cmd, MultiStatementCount, DbType.Int16, 3);
        for (var i = 1; i <= 6; i++)
            AddParameter(cmd, i.ToString(CultureInfo.InvariantCulture), DbType.Int32, i * 10);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var rows = new List<int[]>();
        do
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            rows.Add(Enumerable.Range(0, reader.FieldCount).Select(reader.GetInt32).ToArray());
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        while (await reader.NextResultAsync(ct).ConfigureAwait(false));

        // Then 3 result sets are returned
        Assert.Equal(3, rows.Count);

        // And the first result set contains row [10]
        Assert.Equal([10], rows[0]);

        // And the second result set contains row [20, 30]
        Assert.Equal([20, 30], rows[1]);

        // And the third result set contains row [40, 50, 60]
        Assert.Equal([40, 50, 60], rows[2]);
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(CancellationToken cancellationToken)
    {
        var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        connection.PreventPooling();
        return connection;
    }

    private static string UniqueName(string prefix) => $"{prefix}_{Guid.NewGuid():N}";

    private static DbParameter AddParameter(DbCommand command, string name, DbType dbType, object value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = dbType;
        parameter.Value = value;
        command.Parameters.Add(parameter);
        return parameter;
    }
}
