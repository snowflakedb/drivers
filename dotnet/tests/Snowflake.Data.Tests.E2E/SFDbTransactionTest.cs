extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Reflection;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public sealed class SFDbTransactionTest : LiveE2ETestBase
{
    private const int TransactionAlreadyActiveErrorCode = 270077;
    private const int SessionGoneErrorCode = 390111;

    public SFDbTransactionTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeFact]
    public async Task ShouldExposeOwningConnectionOnTransactionAsync()
    {
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        using var t1 = conn.BeginTransaction();

        Assert.Same(UnderlyingConnection(conn), t1.Connection);
    }

    [SnowflakeFact]
    public async Task ShouldUseReadCommittedIsolationLevelByDefaultAsync()
    {
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        using var t1 = conn.BeginTransaction();

        Assert.Equal(IsolationLevel.ReadCommitted, t1.IsolationLevel);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.Thrice)]
    public async Task ShouldRollBackTransactionWhenDisposedAsync()
    {
        var tableName = UniqueTableName();
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}(c INT)");

            using (var t1 = await BeginTransactionAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false))
            {
                using var t1c1 = conn.CreateCommand();
                t1c1.Transaction = t1;
                t1c1.CommandText = $"insert into {tableName} values (1)";
                t1c1.ExecuteNonQuery();
            }

            using var c2 = conn.CreateCommand();
            c2.CommandText = $"SELECT * FROM {tableName}";
            using var reader2 = c2.ExecuteReader();
            Assert.False(reader2.Read());
        }
        finally
        {
            ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeFact]
    public async Task ShouldNotRollBackAfterTransactionIsCommittedAsync()
    {
        var tableName = UniqueTableName();
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}(x TIMESTAMP_NTZ, a INTEGER)");

            using (var transaction = await BeginTransactionAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false))
            {
                using var t1c1 = conn.CreateCommand();
                t1c1.Transaction = transaction;
                t1c1.CommandText = $"insert into {tableName} values (current_timestamp(), 1), (current_timestamp(), 2), (current_timestamp(), 3)";
                t1c1.ExecuteNonQuery();
                t1c1.Transaction.Commit();

                using var t1c2 = conn.CreateCommand();
                t1c2.Transaction = transaction;
                t1c2.CommandText = "BEGIN";
                t1c2.ExecuteNonQuery();

                using var t1c3 = conn.CreateCommand();
                t1c3.Transaction = transaction;
                t1c3.CommandText = $"insert into {tableName} values (current_timestamp(), 4)";
                t1c3.ExecuteNonQuery();
                t1c3.Transaction.Rollback();
            }

            Assert.Equal(4, CountRows(conn, tableName));
        }
        finally
        {
            ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.Once)]
    public async Task ShouldRollBackOnlySecondOfTwoTransactionsAsync()
    {
        var tableName = UniqueTableName();
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}(x TIMESTAMP_NTZ, a INTEGER)");

            using (var transaction = conn.BeginTransaction())
            {
                using var t1c1 = conn.CreateCommand();
                t1c1.Transaction = (DbTransaction)transaction;
                t1c1.CommandText = $"insert into {tableName} values (current_timestamp(), 1), (current_timestamp(), 2), (current_timestamp(), 3)";
                t1c1.ExecuteNonQuery();
                t1c1.Transaction.Commit();
            }

            using (var transaction2 = await BeginTransactionAsync(conn, TestContext.Current.CancellationToken).ConfigureAwait(false))
            {
                using var t2c2 = conn.CreateCommand();
                t2c2.Transaction = transaction2;
                t2c2.CommandText = $"insert into {tableName} values (current_timestamp(), 4)";
                t2c2.ExecuteNonQuery();
                t2c2.Transaction.Rollback();
            }

            Assert.Equal(3, CountRows(conn, tableName));
        }
        finally
        {
            ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeFact]
    public void ShouldThrowWhenBeginningTransactionOnClosedConnection()
    {
        using var conn = Fixture.Factory.Create(Output);

        AssertThrowsSnowflakeDbException(() => conn.BeginTransaction(), SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION.GetErrorCode());
    }

    [SnowflakeFact]
    public async Task ShouldFailLoudlyOnSecondBeginTransactionAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(ct).ConfigureAwait(false);

        using var first = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);

        if (BehaviorDifference.OldDriverOnly("BD#second-begin-transaction-throws-transaction-already-active"))
        {
            using var second = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
            Assert.True(HasActiveExplicitTransaction(conn));
            return;
        }

        var exception = await Record.ExceptionAsync(() => BeginTransactionAsync(conn, ct)).ConfigureAwait(false);
        var thrown = Assert.IsAssignableFrom<NewSnowflakeDbException>(exception);
        Assert.Equal(TransactionAlreadyActiveErrorCode, thrown.ErrorCode);
        Assert.True(HasActiveExplicitTransaction(conn));
    }

    [SnowflakeFact]
    public async Task ShouldAllowNewTransactionAfterCommitRollbackAndDisposeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(ct).ConfigureAwait(false);

        var committed = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
        await committed.CommitAsync(ct).ConfigureAwait(false);
        Assert.False(HasActiveExplicitTransaction(conn));

        var rolledBack = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
        Assert.True(HasActiveExplicitTransaction(conn));
        await rolledBack.RollbackAsync(ct).ConfigureAwait(false);
        Assert.False(HasActiveExplicitTransaction(conn));

        var disposed = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
        Assert.True(HasActiveExplicitTransaction(conn));
        await disposed.DisposeAsync().ConfigureAwait(false);
        Assert.False(HasActiveExplicitTransaction(conn));

        using var last = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
        Assert.True(HasActiveExplicitTransaction(conn));
        Assert.Same(UnderlyingConnection(conn), last.Connection);
    }

    [SnowflakeFact]
    public async Task ShouldRollBackActiveTransactionOnConnectionCloseAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = UniqueTableName();
        try
        {
            using (var conn = Fixture.Factory.Create(Output))
            {
                await conn.OpenAsync(ct).ConfigureAwait(false);
                ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}(c INT)");

                var transaction = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
                using var insert = conn.CreateCommand();
                insert.Transaction = transaction;
                insert.CommandText = $"insert into {tableName} values (1)";
                await insert.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

                await conn.CloseAsync(ct).ConfigureAwait(false);
            }

            using var verify = Fixture.Factory.Create(Output);
            await verify.OpenAsync(ct).ConfigureAwait(false);
            Assert.Equal(0L, await CountAllRowsAsync(verify, tableName, ct).ConfigureAwait(false));
        }
        finally
        {
            using var cleanup = Fixture.Factory.Create(Output);
            await cleanup.OpenAsync(ct).ConfigureAwait(false);
            ExecuteNonQuery(cleanup, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeFact]
    public async Task ShouldReportServerCommitAfterDdlInsideTransactionAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = UniqueTableName();
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(ct).ConfigureAwait(false);
        try
        {
            using var transaction = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
            using var create = conn.CreateCommand();
            create.Transaction = transaction;
            create.CommandText = $"CREATE OR REPLACE TABLE {tableName}(c INT)";
            await create.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

            // The server commits the transaction implicitly on DDL; the driver's transaction object still reports it as active.
            Assert.False(await HasServerTransactionAsync(conn, ct).ConfigureAwait(false));
            Assert.True(HasActiveExplicitTransaction(conn));

            if (BehaviorDifference.OldDriverOnly("BD#second-begin-transaction-throws-transaction-already-active"))
            {
                using var second = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
                Assert.True(HasActiveExplicitTransaction(conn));
                return;
            }

            var exception = await Record.ExceptionAsync(() => BeginTransactionAsync(conn, ct)).ConfigureAwait(false);
            var thrown = Assert.IsAssignableFrom<NewSnowflakeDbException>(exception);
            Assert.Equal(TransactionAlreadyActiveErrorCode, thrown.ErrorCode);
        }
        finally
        {
            ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.Thrice)]
    public async Task ShouldCommitAndRollbackWithSyncApiAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = UniqueTableName();
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(ct).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}(x TIMESTAMP_NTZ, a INTEGER)");

            using (var committed = conn.BeginTransaction())
            {
                InsertRow(conn, (DbTransaction)committed, tableName, 1);
                committed.Commit();
            }

            Assert.False(HasActiveExplicitTransaction(conn));

            using (var rolledBack = conn.BeginTransaction())
            {
                InsertRow(conn, (DbTransaction)rolledBack, tableName, 2);
                rolledBack.Rollback();
            }

            Assert.False(HasActiveExplicitTransaction(conn));
            Assert.Equal(1, CountRows(conn, tableName));
        }
        finally
        {
            ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");
        }
    }

    [SnowflakeTheory]
    [InlineData(IsolationLevel.ReadUncommitted)]
    [InlineData(IsolationLevel.RepeatableRead)]
    [InlineData(IsolationLevel.Serializable)]
    [InlineData(IsolationLevel.Snapshot)]
    public void ShouldRejectUnsupportedIsolationLevel(IsolationLevel level)
    {
        using var conn = Fixture.Factory.Create(Output);
        conn.Open();

        AssertThrowsSnowflakeDbException(() => UnderlyingConnection(conn).BeginTransaction(level), SFError.UNSUPPORTED_FEATURE.GetErrorCode());

        Assert.False(HasActiveExplicitTransaction(conn));
        using var transaction = conn.BeginTransaction();
        Assert.Equal(IsolationLevel.ReadCommitted, transaction.IsolationLevel);
    }

    [SnowflakeFact(SkipCondition.SkipOnLinux)]
    public async Task ShouldKeepTransactionActiveAfterFailedCommitAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(ct).ConfigureAwait(false);
        var sessionId = await ScalarAsync(conn, "SELECT CURRENT_SESSION()", ct).ConfigureAwait(false);
        var transaction = await BeginTransactionAsync(conn, ct).ConfigureAwait(false);
        using (var killer = Fixture.Factory.Create(Output))
        {
            await killer.OpenAsync(ct).ConfigureAwait(false);
            ExecuteNonQuery(killer, $"SELECT SYSTEM$ABORT_SESSION('{sessionId}')");
        }

        AssertThrowsSnowflakeDbException(() => transaction.Commit(), SessionGoneErrorCode);

        if (BehaviorDifference.OldDriverOnly("BD#failed-commit-or-rollback-keeps-transaction-active"))
        {
            Assert.False(HasActiveExplicitTransaction(conn));
            return;
        }

        Assert.True(HasActiveExplicitTransaction(conn));
        var exception = await Record.ExceptionAsync(() => BeginTransactionAsync(conn, ct)).ConfigureAwait(false);
        Assert.Equal(TransactionAlreadyActiveErrorCode, Assert.IsAssignableFrom<NewSnowflakeDbException>(exception).ErrorCode);

        var disposal = Record.Exception(transaction.Dispose);
        Assert.Null(disposal);
    }

    private static string UniqueTableName() => $"DOTNET_TEST_TRANSACTION_{Guid.NewGuid():N}";

    private static DbConnection UnderlyingConnection(ISnowflakeDbConnection conn)
    {
        using var cmd = conn.CreateCommand();
        return cmd.Connection!;
    }

    private static async Task<DbTransaction> BeginTransactionAsync(
        ISnowflakeDbConnection conn,
        CancellationToken cancellationToken) =>
        await UnderlyingConnection(conn).BeginTransactionAsync(cancellationToken).ConfigureAwait(false);

    private int CountRows(ISnowflakeDbConnection conn, string tableName)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"Select * from {tableName}";
        using var reader = cmd.ExecuteReader();

        var row = 0;
        while (reader.Read())
        {
            var dataInt = reader.GetInt32(1);
            Output.WriteLine(string.Format(CultureInfo.InvariantCulture, "Row {0}: {1}", row, dataInt));
            row++;
        }

        return row;
    }

    private static void InsertRow(ISnowflakeDbConnection conn, DbTransaction transaction, string tableName, int value)
    {
        using var cmd = conn.CreateCommand();
        cmd.Transaction = transaction;
        cmd.CommandText = $"insert into {tableName} values (current_timestamp(), {value})";
        cmd.ExecuteNonQuery();
    }

    private static async Task<string> ScalarAsync(ISnowflakeDbConnection conn, string commandText, CancellationToken cancellationToken)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = commandText;
        var value = await cmd.ExecuteScalarAsync(cancellationToken).ConfigureAwait(false);
        return Convert.ToString(value, CultureInfo.InvariantCulture)!;
    }

    private static void ExecuteNonQuery(ISnowflakeDbConnection conn, string commandText)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = commandText;
        cmd.ExecuteNonQuery();
    }

    private static async Task<long> CountAllRowsAsync(ISnowflakeDbConnection conn, string tableName, CancellationToken cancellationToken)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"SELECT COUNT(*) FROM {tableName}";
        var count = await cmd.ExecuteScalarAsync(cancellationToken).ConfigureAwait(false);
        return Convert.ToInt64(count, CultureInfo.InvariantCulture);
    }

    private static async Task<bool> HasServerTransactionAsync(ISnowflakeDbConnection conn, CancellationToken cancellationToken)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT CURRENT_TRANSACTION()";
        var transactionId = await cmd.ExecuteScalarAsync(cancellationToken).ConfigureAwait(false);
        return transactionId is not null and not DBNull;
    }

    private static bool HasActiveExplicitTransaction(ISnowflakeDbConnection conn)
    {
        var connection = UnderlyingConnection(conn);
        var method = connection.GetType().GetMethod(
            "HasActiveExplicitTransaction",
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        Assert.NotNull(method);
        return (bool)method.Invoke(connection, null)!;
    }

    private static void AssertThrowsSnowflakeDbException(Action action, int? expectedNewDriverErrorCode = null) =>
        AssertSnowflakeDbException(Assert.ThrowsAny<Exception>(action), expectedNewDriverErrorCode);

    private static void AssertSnowflakeDbException(Exception exception, int? expectedNewDriverErrorCode)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            Assert.IsAssignableFrom<OldSnowflakeDbException>(exception);
            return;
        }

        var newException = Assert.IsAssignableFrom<NewSnowflakeDbException>(exception);
        if (expectedNewDriverErrorCode is { } errorCode)
            Assert.Equal(errorCode, newException.ErrorCode);
    }
}
