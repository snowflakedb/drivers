extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbDataReader = Snowflake.Data.Client.SnowflakeDbDataReader;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "Multistatement")]
public sealed class SFMultiStatementsTest : LiveE2ETestBase
{

    public SFMultiStatementsTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    [Trait("Category", "Conversion")]
    public async Task ShouldSelectWithoutBindingAsync()
    {
        // TODO(SNOW-4483010): the BOOLEAN, DATETIME, TIMESTAMP_TZ and TIME result-set converters are not implemented yet.
        Skip.FutureMilestone();

        var testDate = "2020-03-11 12:34:56 +0000";
        var testTime = "12:34:56";
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);

        using var cmd = conn.CreateCommand();
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 5);
        cmd.CommandText = "select 1; select 2, 3; select 4, 5, 6;select true, false, null;" +
                          $"select '{testDate}'::DATETIME, '{testDate}'::TIMESTAMP_TZ, '{testTime}'::TIME";
        using var reader = cmd.ExecuteReader();

        Assert.True(reader.Read());
        Assert.Equal(1, reader.GetDouble(0));
        Assert.Equal(1, reader.GetFloat(0));
        Assert.Equal(1, reader.GetInt64(0));
        Assert.Equal(1, reader.GetInt32(0));
        Assert.Equal(1, reader.GetInt16(0));
        Assert.Equal(1, reader.GetByte(0));
        Assert.Equal(1L, reader.GetValue(0));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(2, reader.GetInt32(0));
        Assert.Equal(3, reader.GetInt32(1));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(4, reader.GetInt32(0));
        Assert.Equal(5, reader.GetInt32(1));
        Assert.Equal(6, reader.GetInt32(2));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.True(reader.GetBoolean(0));
        Assert.False(reader.GetBoolean(1));
        Assert.Equal(DBNull.Value, reader.GetValue(2));
        Assert.False(reader.IsDBNull(0));
        Assert.False(reader.IsDBNull(1));
        Assert.True(reader.IsDBNull(2));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(
            DateTime.Parse(testDate, CultureInfo.InvariantCulture).ToUniversalTime(),
            reader.GetDateTime(0));
        AssertTimestampTzAndTime(reader, testDate, testTime);
        Assert.False(reader.Read());

        Assert.False(reader.NextResult());
        Assert.False(reader.Read());

        reader.Close();
        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact(retriesCount: RetriesCount.Once)]
    [Trait("Category", "Conversion")]
    public async Task ShouldReadMultipleResultSetsWithAsyncReaderAsync()
    {
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);

        using var cmd = conn.CreateCommand();
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);
        cmd.CommandText = "select 1; select 2, 3";
        using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.Equal(1, reader.GetDouble(0));
        Assert.Equal(1, reader.GetFloat(0));
        Assert.Equal(1, reader.GetInt64(0));
        Assert.Equal(1, reader.GetInt32(0));
        Assert.Equal(1, reader.GetInt16(0));
        Assert.Equal(1, reader.GetByte(0));
        Assert.Equal(1L, reader.GetValue(0));
        Assert.False(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));

        Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.Equal(2, reader.GetInt32(0));
        Assert.Equal(3, reader.GetInt32(1));
        Assert.False(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));

        Assert.False(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.False(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));

        await reader.CloseAsync().ConfigureAwait(false);
        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact(retriesCount: RetriesCount.Thrice)]
    [Trait("Category", "Conversion")]
    public async Task ShouldSelectWithBindingAsync()
    {
        // TODO(SNOW-4483010): a bound `select ?` returns a REAL column, whose result-set converter is not implemented yet.
        Skip.FutureMilestone();

        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);

        using var cmd = conn.CreateCommand();
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 3);
        for (var i = 1; i <= 6; i++)
            AddParameter(cmd, i.ToString(CultureInfo.InvariantCulture), DbType.Int16, i);
        cmd.CommandText = "select ?; select ?, ?; select ?, ?, ?";
        using var reader = cmd.ExecuteReader();

        Assert.True(reader.Read());
        Assert.Equal(1, reader.GetInt32(0));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(2, reader.GetInt32(0));
        Assert.Equal(3, reader.GetInt32(1));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(4, reader.GetInt32(0));
        Assert.Equal(5, reader.GetInt32(1));
        Assert.Equal(6, reader.GetInt32(2));
        Assert.False(reader.Read());

        Assert.False(reader.NextResult());

        reader.Close();
        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    [Trait("Category", "Conversion")]
    public async Task ShouldExecuteMixedQueryTypesWithBindingAsync()
    {
        var tableName = UniqueName("DOTNET_MS");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            SetResultFormat(conn, ResultFormat);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"create or replace table {tableName}(cola integer, colb string);" +
                              $"insert into {tableName} values (?, ?);" +
                              $"insert into {tableName} values (?, ?), (?, ?);" +
                              $"select * from {tableName};" +
                              $"drop table if exists {tableName}";

            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 5);
            AddParameter(cmd, "1", DbType.Int16, 1);
            AddParameter(cmd, "2", DbType.String, "str1");
            AddParameter(cmd, "3", DbType.Int16, 2);
            AddParameter(cmd, "4", DbType.String, "str2");
            AddParameter(cmd, "5", DbType.Int16, 3);
            AddParameter(cmd, "6", DbType.String, "str3");

            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(1, reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(2, reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(SelectRecordsAffected(3), reader.RecordsAffected);
            Assert.True(reader.Read());
            Assert.Equal(1, reader.GetInt32(0));
            Assert.Equal("str1", reader.GetString(1));
            Assert.True(reader.Read());
            Assert.Equal(2, reader.GetInt32(0));
            Assert.Equal("str2", reader.GetString(1));
            Assert.True(reader.Read());
            Assert.Equal(3, reader.GetInt32(0));
            Assert.Equal("str3", reader.GetString(1));
            Assert.False(reader.Read());

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.False(reader.NextResult());
            reader.Close();
        }
        finally
        {
            DropTableIfExists(conn, tableName);
            await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task ShouldExecuteMixedQueryTypesWithBindingWhenMultiStatementCountIsZeroAsync()
    {
        var tableName = UniqueName("DOTNET_MS");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            var schema = CurrentSchema(conn);
            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"use schema {schema};" +
                              $"create or replace table {tableName}(cola integer, colb string);" +
                              $"insert into {tableName} values (?, ?);" +
                              $"insert into {tableName} values (?, ?), (?, ?);" +
                              $"select * from {tableName};" +
                              $"drop table if exists {tableName}";

            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 0);
            AddParameter(cmd, "1", DbType.Int16, 1);
            AddParameter(cmd, "2", DbType.String, "str1");
            AddParameter(cmd, "3", DbType.Int16, 2);
            AddParameter(cmd, "4", DbType.String, "str2");
            AddParameter(cmd, "5", DbType.Int16, 3);
            AddParameter(cmd, "6", DbType.String, "str3");

            using var reader = cmd.ExecuteReader();

            Assert.True(reader.NextResult());

            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(1, reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(2, reader.RecordsAffected);

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(SelectRecordsAffected(3), reader.RecordsAffected);
            Assert.True(reader.Read());
            Assert.Equal(1, reader.GetInt32(0));
            Assert.Equal("str1", reader.GetString(1));
            Assert.True(reader.Read());
            Assert.Equal(2, reader.GetInt32(0));
            Assert.Equal("str2", reader.GetString(1));
            Assert.True(reader.Read());
            Assert.Equal(3, reader.GetInt32(0));
            Assert.Equal("str3", reader.GetString(1));
            Assert.False(reader.Read());

            Assert.True(reader.NextResult());
            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.False(reader.NextResult());
            reader.Close();
        }
        finally
        {
            DropTableIfExists(conn, tableName);
            conn.Close();
        }
    }

    [SnowflakeFact]
    public async Task ShouldReturnTotalRowsAffectedFromMultiStatementExecuteNonQueryAsync()
    {
        var tableName = UniqueName("DOTNET_MS");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            SetResultFormat(conn, ResultFormat);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"create or replace temporary table {tableName}(cola integer, colb string);" +
                              $"insert into {tableName} values (?, ?);" +
                              $"insert into {tableName} values (?, ?), (?, ?);" +
                              $"select * from {tableName};" +
                              $"drop table if exists {tableName}";

            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 5);
            AddParameter(cmd, "1", DbType.Int16, 1);
            AddParameter(cmd, "2", DbType.String, "str1");
            AddParameter(cmd, "3", DbType.Int16, 2);
            AddParameter(cmd, "4", DbType.String, "str2");
            AddParameter(cmd, "5", DbType.Int16, 3);
            AddParameter(cmd, "6", DbType.String, "str3");

            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(BehaviorDifference.OldDriverOnly("BD#multistatement-execute-non-query-includes-select-rows") ? 3 : 6, count);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
            await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task ShouldReportRowsAffectedForAllQueryTypesAsync()
    {
        var tableName = UniqueName("DOTNET_MS");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            SetResultFormat(conn, ResultFormat);
            var role = CurrentRole(conn);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = "select 1;" +
                              $"create or replace temporary table {tableName}(c1 varchar);" +
                              $"explain using text select * from {tableName};" +
                              "show parameters;" +
                              $"insert into {tableName} values ('str1');" +
                              $"desc table {tableName};" +
                              $"list @%{tableName};" +
                              $"remove @%{tableName};" +
                              $"create or replace temporary procedure P1_{tableName}() returns varchar language javascript as $$ return ''; $$;" +
                              $"call P1_{tableName}();" +
                              $"use role {role}";

            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 11);

            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.True(reader.HasRows);
            Assert.Equal(SelectRecordsAffected(1), reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            AssertRowReturningRecordsAffected(reader, minimumRows: 1);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            AssertRowReturningRecordsAffected(reader, minimumRows: 1);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            Assert.Equal(1, reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            AssertRowReturningRecordsAffected(reader, minimumRows: 1);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.False(reader.HasRows);
            Assert.Equal(0, reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.False(reader.HasRows);
            Assert.Equal(0, reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            AssertRowReturningRecordsAffected(reader, minimumRows: 1);

            Assert.True(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.True(reader.HasRows);
            Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

            Assert.False(await reader.NextResultAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            await reader.CloseAsync().ConfigureAwait(false);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
            await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task ShouldHonorMultiStatementCountFromSessionAndParameterAsync()
    {
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);

        using var cmd = conn.CreateCommand();
        cmd.CommandText = "alter session set MULTI_STATEMENT_COUNT=1";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        cmd.CommandText = "select 1; select 2; select 3";
        await AssertMultiStatementCountMismatchAsync(cmd, TestContext.Current.CancellationToken).ConfigureAwait(false);

        cmd.CommandText = "alter session set MULTI_STATEMENT_COUNT=0";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        cmd.CommandText = "select 1; select 2; select 3";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        var stmtCountParam = cmd.CreateParameter();
        stmtCountParam.ParameterName = "MULTI_STATEMENT_COUNT";
        stmtCountParam.DbType = DbType.Int16;
        stmtCountParam.Value = 4;
        cmd.Parameters.Add(stmtCountParam);

        cmd.CommandText = "select 1; select 2; select 3";
        await AssertMultiStatementCountMismatchAsync(cmd, TestContext.Current.CancellationToken).ConfigureAwait(false);

        cmd.Parameters.Clear();
        stmtCountParam = cmd.CreateParameter();
        stmtCountParam.ParameterName = "MULTI_STATEMENT_COUNT";
        stmtCountParam.DbType = DbType.Int16;
        stmtCountParam.Value = 3;
        cmd.Parameters.Add(stmtCountParam);

        cmd.CommandText = "select 1; select 2; select 3";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        cmd.Parameters.Clear();
        cmd.CommandText = "alter session set MULTI_STATEMENT_COUNT=1";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        stmtCountParam = cmd.CreateParameter();
        stmtCountParam.ParameterName = "MULTI_STATEMENT_COUNT";
        stmtCountParam.DbType = DbType.Int16;
        stmtCountParam.Value = 3;
        cmd.Parameters.Add(stmtCountParam);

        cmd.CommandText = "select 1; select 2; select 3";
        await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReturnResultSetForAllQueryTypesAsync()
    {
        var tableName = UniqueName("DOTNET_MS");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            SetResultFormat(conn, ResultFormat);
            var role = CurrentRole(conn);

            using var cmd = conn.CreateCommand();
            cmd.CommandText = "set query_tag = (select 'dummy_tag');" +
                              "alter session set query_tag='dummy_tag';" +
                              "select 1;" +
                              $"create or replace temporary table {tableName}(c1 varchar);" +
                              $"explain using text select * from {tableName};" +
                              "show parameters;" +
                              $"insert into {tableName} values ('str1');" +
                              $"update {tableName} set c1 = 'str2';" +
                              $"select * from {tableName};" +
                              $"desc table {tableName};" +
                              $"copy into @%{tableName} from {tableName};" +
                              $"list @%{tableName};" +
                              $"remove @%{tableName};" +
                              $"create or replace temporary procedure P1_{tableName}() returns varchar language javascript as $$ return ''; $$;" +
                              $"call P1_{tableName}();" +
                              $"use role {role}";

            const int stmtCount = 16;
            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, stmtCount);

            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.True(reader.HasRows);
            Assert.True(reader.Read());

            for (var i = 1; i < stmtCount; i++)
            {
                Assert.True(reader.NextResult());
                Assert.True(reader.HasRows);
                Assert.True(reader.Read());
            }

            Assert.False(reader.NextResult());
            reader.Close();
        }
        finally
        {
            DropTableIfExists(conn, tableName);
            await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task ShouldExecuteMultipleUseStatementsAsync()
    {
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);
        var schema = CurrentSchema(conn);

        using var cmd = conn.CreateCommand();
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 3);
        cmd.CommandText = $"use schema {schema}; use schema {schema}; select 1";
        using var reader = cmd.ExecuteReader();

        Assert.True(reader.HasRows);
        Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

        Assert.True(reader.NextResult());
        Assert.True(reader.HasRows);
        Assert.Equal(NoResultRecordsAffected(), reader.RecordsAffected);

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(1, reader.GetInt32(0));
        Assert.False(reader.Read());

        Assert.False(reader.NextResult());

        reader.Close();
        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    [Trait("Category", "Conversion")]
    public async Task ShouldSelectWithMultiStatementCountZeroAsync()
    {
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        SetResultFormat(conn, ResultFormat);

        using var cmd = conn.CreateCommand();
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 0);
        cmd.CommandText = "select 1; select 2; select 3";
        using var reader = cmd.ExecuteReader();

        Assert.True(reader.Read());
        Assert.Equal(1, reader.GetInt32(0));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(2, reader.GetInt32(0));
        Assert.False(reader.Read());

        Assert.True(reader.NextResult());
        Assert.True(reader.Read());
        Assert.Equal(3, reader.GetInt32(0));
        Assert.False(reader.Read());

        Assert.False(reader.NextResult());

        reader.Close();
        await conn.CloseAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReportQueryIdOfCurrentStatementOnReaderAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1; SELECT 2";
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);

        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var firstReaderId = GetQueryId(reader);
        var commandIdOnFirst = GetQueryId(cmd);
        Assert.True(await reader.NextResultAsync(ct).ConfigureAwait(false));
        var secondReaderId = GetQueryId(reader);
        var commandIdOnSecond = GetQueryId(cmd);

        Assert.False(string.IsNullOrEmpty(firstReaderId));
        Assert.False(string.IsNullOrEmpty(secondReaderId));
        Assert.False(string.IsNullOrEmpty(commandIdOnFirst));
        if (BehaviorDifference.OldDriverOnly("BD#multistatement-query-id-semantics"))
        {
            Assert.Equal(firstReaderId, secondReaderId);
            Assert.NotEqual(commandIdOnFirst, commandIdOnSecond);
            Assert.NotEqual(firstReaderId, commandIdOnFirst);
            Assert.NotEqual(firstReaderId, commandIdOnSecond);
        }
        else
        {
            Assert.NotEqual(firstReaderId, secondReaderId);
            Assert.Equal(commandIdOnFirst, commandIdOnSecond);
            Assert.NotEqual(commandIdOnFirst, firstReaderId);
            Assert.NotEqual(commandIdOnFirst, secondReaderId);
        }
    }

    [SnowflakeFact]
    public async Task ShouldReadMultistatementResultsFromQueryIdAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        string queryId;
        using (var cmd = connection.CreateCommand())
        {
            cmd.CommandText = "SELECT 1; SELECT 2, 3";
            AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);
            queryId = await ExecuteInAsyncModeAsync(cmd, ct).ConfigureAwait(false);
        }

        using var resultCmd = connection.CreateCommand();
        using var reader = await GetResultsFromQueryIdAsync(resultCmd, queryId, ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(1, reader.GetInt32(0));
        Assert.True(await reader.NextResultAsync(ct).ConfigureAwait(false));
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(2, reader.GetInt32(0));
        Assert.Equal(3, reader.GetInt32(1));
        Assert.False(await reader.NextResultAsync(ct).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldReturnFirstValueOnExecuteScalarAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 42; SELECT 99";
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);

        var value = await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false);

        Assert.Equal(42L, value);
    }

    [SnowflakeFact]
    public async Task ShouldReportReaderStateAfterLastNextResultAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        var tableName = UniqueName("MS_LAST_RECORDS");
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"CREATE OR REPLACE TEMPORARY TABLE {tableName} (id INT); " +
                          $"INSERT INTO {tableName} VALUES (1), (2)";
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);

        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.NextResultAsync(ct).ConfigureAwait(false));
        Assert.Equal(2, reader.RecordsAffected);
        var schemaBeforeEnd = reader.GetSchemaTable();
        Assert.NotNull(schemaBeforeEnd);
        Assert.NotEmpty(schemaBeforeEnd.Rows);

        Assert.False(await reader.NextResultAsync(ct).ConfigureAwait(false));
        Assert.False(reader.IsClosed);
        Assert.False(reader.HasRows);
        Assert.Equal(0, reader.FieldCount);
        var schemaAfterEnd = reader.GetSchemaTable();
        Assert.NotNull(schemaAfterEnd);
        if (BehaviorDifference.OldDriverOnly("BD#multistatement-reader-state-after-last-result"))
        {
            Assert.Equal(2, reader.RecordsAffected);
            Assert.Equal(schemaBeforeEnd.Rows.Count, schemaAfterEnd.Rows.Count);
        }
        else
        {
            Assert.Equal(-1, reader.RecordsAffected);
            Assert.Empty(schemaAfterEnd.Columns);
            Assert.Equal(GetQueryId(cmd), GetQueryId(reader));
        }
    }

    [SnowflakeFact]
    public async Task ShouldRejectNextResultOnClosedReaderAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);

        using (var singleCmd = connection.CreateCommand())
        {
            singleCmd.CommandText = "SELECT 1";
            using var singleReader = await singleCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            singleReader.Close();

            if (BehaviorDifference.OldDriverOnly("BD#reader-next-result-on-closed-throws"))
            {
                Assert.False(singleReader.NextResult());
                Assert.False(await singleReader.NextResultAsync(ct).ConfigureAwait(false));
            }
            else
            {
                Assert.Equal(270010, Assert.ThrowsAny<NewSnowflakeDbException>(() => singleReader.NextResult()).ErrorCode);
                var asyncError = await Assert.ThrowsAnyAsync<NewSnowflakeDbException>(() => singleReader.NextResultAsync(ct)).ConfigureAwait(false);
                Assert.Equal(270010, asyncError.ErrorCode);
            }
        }

        using var multiCmd = connection.CreateCommand();
        multiCmd.CommandText = "SELECT 1; SELECT 2";
        AddParameter(multiCmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);
        using var multiReader = await multiCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        multiReader.Close();

        if (BehaviorDifference.OldDriverOnly("BD#reader-next-result-on-closed-throws"))
        {
            Assert.True(await multiReader.NextResultAsync(ct).ConfigureAwait(false));
        }
        else
        {
            Assert.Equal(270010, Assert.ThrowsAny<NewSnowflakeDbException>(() => multiReader.NextResult()).ErrorCode);
            var asyncError = await Assert.ThrowsAnyAsync<NewSnowflakeDbException>(() => multiReader.NextResultAsync(ct)).ConfigureAwait(false);
            Assert.Equal(270010, asyncError.ErrorCode);
        }
    }

    [SnowflakeTheory]
    [InlineData(DbType.Int32, null)]
    [InlineData(DbType.String, "two")]
    [InlineData(DbType.Int32, -1)]
    public async Task ShouldRejectInvalidMultiStatementCountAsync(DbType dbType, object? value)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1";
        var parameter = cmd.CreateParameter();
        parameter.ParameterName = "MULTI_STATEMENT_COUNT";
        parameter.DbType = dbType;
        parameter.Value = value;
        cmd.Parameters.Add(parameter);

        if (BehaviorDifference.OldDriverOnly("BD#invalid-multi-statement-count-fails-locally"))
        {
            if (value is null)
            {
                await Assert.ThrowsAsync<NullReferenceException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);
            }
            else if (value is int negative and < 0)
            {
                using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                Assert.Equal(1, reader.GetInt32(0));
            }
            else
            {
                await Assert.ThrowsAsync<OldSnowflakeDbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);
            }
        }
        else
        {
            var thrown = await Assert.ThrowsAnyAsync<NewSnowflakeDbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);
            Assert.Equal(270003, thrown.ErrorCode);
        }
    }

    [SnowflakeFact]
    public async Task ShouldRejectDbNullMultiStatementCountAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1";
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int32, DBNull.Value);

        if (BehaviorDifference.OldDriverOnly("BD#invalid-multi-statement-count-fails-locally"))
        {
            await Assert.ThrowsAsync<NullReferenceException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);
        }
        else
        {
            var thrown = await Assert.ThrowsAnyAsync<NewSnowflakeDbException>(() => cmd.ExecuteReaderAsync(ct)).ConfigureAwait(false);
            Assert.Equal(270003, thrown.ErrorCode);
        }
    }

    [SnowflakeFact]
    public async Task ShouldReportParentQueryIdAfterExecuteNonQueryAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenConnectionAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 1; SELECT 2";
        AddParameter(cmd, "MULTI_STATEMENT_COUNT", DbType.Int16, 2);

        await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        var commandQueryId = GetQueryId(cmd);
        Assert.False(string.IsNullOrEmpty(commandQueryId));

        using var resultCmd = connection.CreateCommand();
        using var reader = await GetResultsFromQueryIdAsync(resultCmd, commandQueryId, ct).ConfigureAwait(false);
        if (BehaviorDifference.OldDriverOnly("BD#multistatement-query-id-semantics"))
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal(2, reader.GetInt32(0));
            Assert.False(await reader.NextResultAsync(ct).ConfigureAwait(false));
        }
        else
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal(1, reader.GetInt32(0));
            Assert.True(await reader.NextResultAsync(ct).ConfigureAwait(false));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal(2, reader.GetInt32(0));
            Assert.False(await reader.NextResultAsync(ct).ConfigureAwait(false));
        }
    }

    private static int NoResultRecordsAffected() =>
        BehaviorDifference.OldDriverOnly("BD#no-result-statements-records-affected-minus-one") ? 0 : -1;

    private static int SelectRecordsAffected(int rowCount) =>
        BehaviorDifference.OldDriverOnly("BD#select-rows-affected-reports-row-count") ? -1 : rowCount;

    private static void AssertRowReturningRecordsAffected(DbDataReader reader, int minimumRows)
    {
        if (BehaviorDifference.OldDriverOnly("BD#row-returning-statements-rows-affected-report-row-count"))
            Assert.True(reader.RecordsAffected is 0 or -1);
        else
            Assert.True(reader.RecordsAffected >= minimumRows);
    }

    private static async Task AssertMultiStatementCountMismatchAsync(DbCommand cmd, CancellationToken cancellationToken)
    {
        var thrown = await Assert.ThrowsAnyAsync<DbException>(
            () => cmd.ExecuteNonQueryAsync(cancellationToken)).ConfigureAwait(false);
        MultiStatementErrorAssert.CountMismatch(thrown);
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(CancellationToken cancellationToken)
    {
        var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(cancellationToken).ConfigureAwait(false);
        conn.PreventPooling();
        return conn;
    }

    private static string UniqueName(string prefix) => $"{prefix}_{Guid.NewGuid():N}";

    private static void SetResultFormat(ISnowflakeDbConnection conn, string resultFormat) =>
        ExecuteNonQuery(conn, $"alter session set DOTNET_QUERY_RESULT_FORMAT = {(resultFormat == "ARROW" ? "ARROW_FORCE" : resultFormat)}");

    private static void DropTableIfExists(ISnowflakeDbConnection conn, string tableName)
    {
        try
        {
            ExecuteNonQuery(conn, $"drop table if exists {tableName}");
        }
        catch (Exception)
        {
        }
    }

    private static void ExecuteNonQuery(ISnowflakeDbConnection connection, string commandText)
    {
        using var command = connection.CreateCommand();
        command.CommandText = commandText;
        command.ExecuteNonQuery();
    }

    private static string CurrentSchema(ISnowflakeDbConnection conn)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "select current_schema()";
        return Convert.ToString(cmd.ExecuteScalar(), CultureInfo.InvariantCulture)!;
    }

    private static string CurrentRole(ISnowflakeDbConnection conn)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "select current_role()";
        return Convert.ToString(cmd.ExecuteScalar(), CultureInfo.InvariantCulture)!;
    }

    private static string GetQueryId(DbDataReader reader) => reader switch
    {
        OldSnowflakeDbDataReader old => old.GetQueryId(),
        NewSnowflakeDbDataReader current => current.GetQueryId(),
        _ => throw new InvalidOperationException($"Unexpected reader type {reader.GetType()}"),
    };

    private static string GetQueryId(DbCommand cmd) => cmd switch
    {
        OldSnowflakeDbCommand old => old.GetQueryId(),
        NewSnowflakeDbCommand current => current.GetQueryId() ?? throw new InvalidOperationException("Command has no query ID"),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static Task<string> ExecuteInAsyncModeAsync(DbCommand cmd, CancellationToken cancellationToken) => cmd switch
    {
        OldSnowflakeDbCommand old => old.ExecuteAsyncInAsyncMode(cancellationToken),
        NewSnowflakeDbCommand current => current.ExecuteAsyncInAsyncMode(cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static Task<DbDataReader> GetResultsFromQueryIdAsync(DbCommand cmd, string queryId, CancellationToken cancellationToken) => cmd switch
    {
        OldSnowflakeDbCommand old => old.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        NewSnowflakeDbCommand current => current.GetResultsFromQueryIdAsync(queryId, cancellationToken),
        _ => throw new InvalidOperationException($"Unexpected command type {cmd.GetType()}"),
    };

    private static DbParameter AddParameter(IDbCommand command, string name, DbType dbType, object value)
    {
        var parameter = (DbParameter)command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = dbType;
        parameter.Value = value;
        command.Parameters.Add(parameter);
        return parameter;
    }

    private static void AssertTimestampTzAndTime(DbDataReader reader, string testDate, string testTime)
    {
        var expectedOffset = DateTimeOffset.Parse(testDate, CultureInfo.InvariantCulture).ToUniversalTime();
        var expectedTime = TimeSpan.Parse(testTime, CultureInfo.InvariantCulture);
        if (reader is OldSnowflakeDbDataReader oldReader)
        {
            Assert.Equal(expectedOffset, oldReader.GetValue(1));
            Assert.Equal(expectedTime, oldReader.GetTimeSpan(2));
            return;
        }

        Assert.Equal(expectedOffset, reader.GetValue(1));
        Assert.Equal(expectedTime, reader.GetFieldValue<TimeSpan>(2));
    }
}
