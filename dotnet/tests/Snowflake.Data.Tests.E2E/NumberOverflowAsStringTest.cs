extern alias OldDriver;
using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbDataAdapter = Snowflake.Data.Client.SnowflakeDbDataAdapter;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbDataAdapter = OldDriver::Snowflake.Data.Client.SnowflakeDbDataAdapter;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "Conversion")]
public sealed class NumberOverflowAsStringTest : LiveE2ETestBase
{
    private const string BigNumber = "99999999999999999999999999999999";
    private const string BigNonIntNumber = "9999999999999999999999999999999.9";

    public NumberOverflowAsStringTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeTheory]
    [InlineData(BigNumber, 38, 0)]
    [InlineData(BigNonIntNumber, 37, 1)]
    public async Task ShouldReturnStringFromGetValueForOverflowWhenFlagIsSetAsync(string insert, int precision, int scale)
    {
        Skip.FutureMilestone("ALLOW_NUMBER_OVERFLOW_AS_STRING is not implemented (SNOW-4636723)");

        var tableName = UniqueTableName();
        using var conn = OpenConnectionWithFlag(ResultFormat);
        try
        {
            CreateNumberTable(conn, tableName, precision, scale);
            using var cmd1 = conn.CreateCommand();
            cmd1.CommandText = $"INSERT INTO {tableName} VALUES ('{insert}'::NUMBER({precision},{scale}))";
            await cmd1.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"SELECT cola FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            var value = reader.GetValue(0);
            Assert.IsType<string>(value);
            Assert.Equal(insert, (string)value);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldThrowOverflowFromGetValueWhenFlagIsNotSetAsync()
    {
        var tableName = UniqueTableName();
        using var conn = OpenConnectionWithoutFlag(ResultFormat);
        try
        {
            CreateNumberTable(conn, tableName, 38, 0);
            using var cmd1 = conn.CreateCommand();
            cmd1.CommandText = $"INSERT INTO {tableName} VALUES ('{BigNumber}'::NUMBER(38,0))";
            await cmd1.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"SELECT cola FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            GetterMatrix.AssertFails(() => reader.GetValue(0), typeof(OverflowException), typeof(OverflowException));
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldReturnRawStringFromGetStringWhenFlagIsNotSetAsync()
    {
        using var conn = OpenConnectionWithoutFlag(ResultFormat);
        var tableName = UniqueTableName();
        try
        {
            CreateNumberTable(conn, tableName, 38, 0);
            using var cmd1 = conn.CreateCommand();
            cmd1.CommandText = $"INSERT INTO {tableName} VALUES ('{BigNumber}'::NUMBER(38,0))";
            await cmd1.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"SELECT cola FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.Equal(BigNumber, reader.GetString(0));
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldThrowOverflowFromDataAdapterFillWhenFlagIsNotSetAsync()
    {
        using var conn = OpenConnectionWithoutFlag(ResultFormat);
        var tableName = UniqueTableName();
        try
        {
            CreateNumberTable(conn, tableName, 38, 0);
            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"INSERT INTO {tableName} VALUES ('{BigNumber}'::NUMBER(38,0))";
            await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            using var select = conn.CreateCommand();
            select.CommandText = $"SELECT cola FROM {tableName}";
            using var adapter = CreateAdapter(select);
            var dataTable = new DataTable();
            GetterMatrix.AssertFails(() => adapter.Fill(dataTable), typeof(OverflowException), typeof(OverflowException));
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldStoreOverflowAsStringInPreTypedColumnOnDataAdapterFillAsync()
    {
        Skip.FutureMilestone("ALLOW_NUMBER_OVERFLOW_AS_STRING is not implemented (SNOW-4636723)");

        using var conn = OpenConnectionWithFlag(ResultFormat);
        var tableName = UniqueTableName();
        try
        {
            CreateNumberTable(conn, tableName, 38, 0);
            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"INSERT INTO {tableName} VALUES ('{BigNumber}'::NUMBER(38,0))";
            await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            var dataTable = new DataTable();
            dataTable.Columns.Add("COLA", typeof(string));

            using var select = conn.CreateCommand();
            select.CommandText = $"SELECT cola FROM {tableName}";
            using var adapter = CreateAdapter(select);
            adapter.Fill(dataTable);

            Assert.Equal(1, dataTable.Rows.Count);
            Assert.Equal(BigNumber, (string)dataTable.Rows[0]["COLA"]);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldReadMixedOverflowAndRegularRowsAsync()
    {
        Skip.FutureMilestone("ALLOW_NUMBER_OVERFLOW_AS_STRING is not implemented (SNOW-4636723)");

        const string SmallNumber = "42";
        var tableName = UniqueTableName();

        using var conn = OpenConnectionWithFlag(ResultFormat);
        try
        {
            CreateNumberTable(conn, tableName, 38, 0);
            using var cmd = conn.CreateCommand();
            cmd.CommandText =
                $"INSERT INTO {tableName} VALUES ('{SmallNumber}'::NUMBER(38,0)), ('{BigNumber}'::NUMBER(38,0))";
            await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            cmd.CommandText = $"SELECT cola FROM {tableName} ORDER BY cola";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            var smallVal = reader.GetValue(0);
            if (ResultFormat == "JSON")
                Assert.Equal(42L, smallVal);
            else
                Assert.Equal(42m, smallVal);

            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.IsType<string>(reader.GetValue(0));
            Assert.Equal(BigNumber, (string)reader.GetValue(0));

            Assert.False(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    private ISnowflakeDbConnection OpenConnectionWithFlag(string resultFormat)
    {
        var baseConnectionString = Fixture.Factory.Create(Output).ConnectionString;
        var conn = Fixture.Factory.Create(
            Output,
            AppendParam(baseConnectionString, "ALLOW_NUMBER_OVERFLOW_AS_STRING=true;"));
        conn.Open();
        SetResultFormat(conn, resultFormat);
        return conn;
    }

    private ISnowflakeDbConnection OpenConnectionWithoutFlag(string resultFormat)
    {
        var conn = Fixture.Factory.Create(Output);
        conn.Open();
        SetResultFormat(conn, resultFormat);
        return conn;
    }

    private static void SetResultFormat(ISnowflakeDbConnection conn, string resultFormat)
    {
        using var command = conn.CreateCommand();
        command.CommandText = resultFormat == "ARROW"
            ? "ALTER SESSION SET DOTNET_QUERY_RESULT_FORMAT = ARROW_FORCE"
            : $"ALTER SESSION SET DOTNET_QUERY_RESULT_FORMAT = {resultFormat}";
        try
        {
            command.ExecuteNonQuery();
        }
        catch (DbException ex) when (ex.Message.Contains("invalid parameter"))
        {
        }
    }

    private static string UniqueTableName() => $"NUMBER_OVERFLOW_{Guid.NewGuid():N}";

    private static void CreateNumberTable(ISnowflakeDbConnection conn, string tableName, int precision, int scale)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"CREATE OR REPLACE TABLE {tableName} (cola NUMBER({precision},{scale}))";
        command.ExecuteNonQuery();
    }

    private static void DropTableIfExists(ISnowflakeDbConnection conn, string tableName)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
        command.ExecuteNonQuery();
    }

    private static string AppendParam(string connectionString, string extra)
    {
        if (connectionString.EndsWith(";", StringComparison.Ordinal))
            return connectionString + extra;
        return connectionString + ";" + extra;
    }

    private static DbDataAdapter CreateAdapter(DbCommand selectCommand)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            return new OldSnowflakeDbDataAdapter((OldSnowflakeDbCommand)selectCommand);
        return new NewSnowflakeDbDataAdapter((NewSnowflakeDbCommand)selectCommand);
    }
}
