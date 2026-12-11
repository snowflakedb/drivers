extern alias OldDriver;
using System.Data.Common;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.Text;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSFDataType = OldDriver::Snowflake.Data.Core.SFDataType;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "Conversion")]
public sealed class SFBindTest : LiveE2ETestBase
{
    private const string TablePrefix = "DOTNET_TEST_SFBIND";
    private const int UnsupportedSnowflakeTypeErrorCode = 270054;
    private const int UnsupportedFeatureErrorCode = 270009;
    private const int InvalidBindValueErrorCode = 2086;
    private const int UnsupportedDataTypeErrorCode = 2040;
    private const int InvalidDataConversionErrorCode = 270003;
    private const string FormatYmd = "yyyy/MM/dd";
    private const string FormatHms = "HH\\:mm\\:ss";
    private const string FormatHmsf = "HH\\:mm\\:ss\\.fff";
    private const string FormatYmdHms = "yyyy/MM/dd HH\\:mm\\:ss";
    private const string FormatYmdHmsZ = "yyyy/MM/dd HH\\:mm\\:ss zzz";

    public SFBindTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public static TheoryData<string, string, DbType, object, string> BindingCases => new()
    {
        { "NUMBER(38,0)", "TO_VARCHAR(c)", DbType.Int64, 9007199254740993L, "9007199254740993" },
        { "NUMBER(38,0)", "TO_VARCHAR(c)", DbType.Int64, long.MinValue, "-9223372036854775808" },
        { "NUMBER(38,0)", "TO_VARCHAR(c)", DbType.Int64, long.MaxValue, "9223372036854775807" },
        { "NUMBER(38,0)", "TO_VARCHAR(c)", DbType.Int32, 0, "0" },
        { "NUMBER(10,2)", "TO_VARCHAR(c)", DbType.Decimal, -12.34m, "-12.34" },
        { "NUMBER(10,2)", "TO_VARCHAR(c)", DbType.Decimal, 0m, "0.00" },
        { "NUMBER(10,2)", "TO_VARCHAR(c)", DbType.Decimal, 12.34m, "12.34" },
        { "DOUBLE", "TO_VARCHAR(c)", DbType.Double, 2.5d, "2.5" },
        { "BOOLEAN", "TO_VARCHAR(c)", DbType.Boolean, true, "true" },
        { "VARCHAR", "c", DbType.String, "zażółć", "zażółć" },
        { "VARCHAR", "'[' || c || ']'", DbType.String, string.Empty, "[]" },
        { "BINARY", "TO_VARCHAR(c, 'HEX')", DbType.Binary, new byte[] { 0xAB, 0x01, 0xFF }, "AB01FF" },
        { "BINARY", "'[' || TO_VARCHAR(c, 'HEX') || ']'", DbType.Binary, Array.Empty<byte>(), "[]" },
        { "DATE", "TO_VARCHAR(c, 'YYYY-MM-DD')", DbType.Date, new DateTime(2024, 2, 29), "2024-02-29" },
        { "TIME(9)", "TO_VARCHAR(c, 'HH24:MI:SS.FF9')", DbType.Time, new DateTime(2024, 2, 29, 13, 45, 30).AddTicks(1234567), "13:45:30.123456700" },
        { "TIMESTAMP_NTZ(9)", "TO_VARCHAR(c, 'YYYY-MM-DD HH24:MI:SS.FF9')", DbType.DateTime, new DateTime(1969, 7, 21, 2, 56, 15).AddTicks(1234567), "1969-07-21 02:56:15.123456700" },
        { "TIMESTAMP_TZ(9)", "TO_VARCHAR(c, 'YYYY-MM-DD HH24:MI:SS.FF9 TZH:TZM')", DbType.DateTimeOffset, new DateTimeOffset(2024, 2, 29, 13, 45, 30, TimeSpan.FromMinutes(345)), "2024-02-29 13:45:30.000000000 +05:45" },
    };

    public static TheoryData<string, string, DbType, object, string> ServerConvertedTextCases => new()
    {
        { "NUMBER(10,0)", "TO_VARCHAR(c)", DbType.Int32, "12", "12" },
        { "NUMBER(10,2)", "TO_VARCHAR(c)", DbType.Int16, 3.75d, "3.75" },
        { "BOOLEAN", "TO_VARCHAR(c)", DbType.Boolean, 1, "false" },
        { "BOOLEAN", "TO_VARCHAR(c)", DbType.Boolean, "yes", "false" },
        { "DOUBLE", "TO_VARCHAR(c)", DbType.Double, 7, "7" },
        { "VARCHAR", "c", DbType.String, 42, "42" },
        { "VARCHAR", "c", DbType.String, true, "True" },
        { "VARCHAR", "c", DbType.String, new DateTime(1969, 7, 20, 20, 17, 40), "07/20/1969 20:17:40" },
        { "NUMBER(38,0)", "TO_VARCHAR(c)", DbType.String, 42, "42" },
        { "DATE", "TO_VARCHAR(c, 'YYYY-MM-DD')", DbType.String, "2024-02-29", "2024-02-29" },
    };

    public static TheoryData<string, string, string, object, string> SnowflakeTypeOverrideCases => new()
    {
        { "TIMESTAMP_LTZ(9)", "TO_VARCHAR(DATE_PART(EPOCH_NANOSECOND, c))", "TIMESTAMP_LTZ", new DateTimeOffset(2024, 2, 29, 13, 45, 30, TimeSpan.FromMinutes(345)), "1709193630000000000" },
        { "VARCHAR", "c", "TEXT", 42, "42" },
        { "DATE", "TO_VARCHAR(c, 'YYYY-MM-DD')", "DATE", new DateTime(1969, 7, 20, 20, 17, 40), "1969-07-20" },
    };

    [SnowflakeFact]
    public async Task ShouldInsertRowsUsingArrayBindingAsync()
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(conn, tableName, "cola INTEGER", "colb STRING");

            using var cmd = CreateCommand(conn, $"insert into {tableName} values (?, ?)");
            AddParameter(cmd, "1", DbType.Int16, new[] { 1, 2, 3 });
            AddParameter(cmd, "2", DbType.String, new[] { "str1", "str2", "str3" });

            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(3, count);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeTheory(retriesCount: RetriesCount.Thrice)]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ShouldBindNullValueAsync(bool bindDbNull)
    {
        // TODO(SNOW-4382591): SnowflakeDbException construction, ErrorCode and QueryId
        Skip.FutureMilestone();

        object? nullValue = bindDbNull ? DBNull.Value : null;
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(
                conn,
                tableName,
                "intData NUMBER",
                "fixedNumericData NUMBER(10,1)",
                "floatingNumData DOUBLE",
                "stringData VARCHAR",
                "binaryData BINARY",
                "boolData BOOLEAN",
                "dateData DATE",
                "timeData TIME",
                "dateTimeData DATETIME",
                "dateTimeWithTimeZone TIMESTAMP_TZ");
            foreach (DbType type in Enum.GetValues(typeof(DbType)))
            {
                var isTypeSupported = true;
                string colName;
                using (var command = conn.CreateCommand())
                {
                    var param = command.CreateParameter();
                    param.ParameterName = "p0";
                    param.DbType = type;

                    switch (type)
                    {
                        case DbType.SByte:
                        case DbType.Int16:
                        case DbType.Int32:
                        case DbType.Int64:
                        case DbType.Byte:
                        case DbType.UInt16:
                        case DbType.UInt32:
                        case DbType.UInt64:
                            colName = "intData";
                            break;
                        case DbType.Decimal:
                        case DbType.VarNumeric:
                            colName = "fixedNumericData";
                            break;
                        case DbType.Boolean:
                            colName = "boolData";
                            break;
                        case DbType.Double:
                        case DbType.Single:
                            colName = "floatingNumData";
                            break;
                        case DbType.Guid:
                        case DbType.AnsiString:
                        case DbType.String:
                        case DbType.StringFixedLength:
                            colName = "stringData";
                            break;
                        case DbType.Date:
                            colName = "dateData";
                            break;
                        case DbType.Time:
                            colName = "timeData";
                            break;
                        case DbType.DateTime:
                        case DbType.DateTime2:
                            colName = "dateTimeData";
                            break;
                        case DbType.DateTimeOffset:
                            colName = "dateTimeWithTimeZone";
                            break;
                        case DbType.Binary:
                            colName = "binaryData";
                            break;
                        default:
                            colName = "stringData";
                            isTypeSupported = false;
                            break;
                    }

                    if (isTypeSupported)
                    {
                        command.CommandText = $"insert into {tableName}({colName}) values(:p0)";
                        param.Value = nullValue;
                        command.Parameters.Add(param);
                        var rowsInserted = await command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                        Assert.Equal(1, rowsInserted);
                    }
                    else
                    {
                        try
                        {
                            command.CommandText = $"insert into {tableName}(stringData) values(:p0)";
                            param.Value = nullValue;
                            command.Parameters.Add(param);
                            await command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                        }
                        catch (DbException e) when (IsSnowflakeDbException(e))
                        {
                            Assert.Equal(270053, e.ErrorCode);
                        }
                    }
                }

                if (isTypeSupported)
                {
                    using var reader = ExecuteReader(conn, $"select {colName} from {tableName};");
                    reader.Read();
                    Assert.True(reader.IsDBNull(0));
                }

                ExecuteNonQuery(conn, $"DELETE FROM {tableName}");
            }
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldBindValueAsync()
    {
        // TODO(SNOW-4382591): SnowflakeDbException construction, ErrorCode and QueryId
        Skip.FutureMilestone();

        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(
                conn,
                tableName,
                "intData NUMBER",
                "fixedNumericData NUMBER(10,1)",
                "floatingNumData DOUBLE",
                "stringData VARCHAR",
                "binaryData BINARY",
                "boolData BOOLEAN",
                "dateData DATE",
                "timeData TIME",
                "dateTimeData DATETIME",
                "dateTimeWithTimeZone TIMESTAMP_TZ");

            foreach (DbType type in Enum.GetValues(typeof(DbType)))
            {
                var isTypeSupported = true;
                string colName;
                using (var command = conn.CreateCommand())
                {
                    var param = command.CreateParameter();
                    param.ParameterName = "p0";
                    param.DbType = type;

                    switch (type)
                    {
                        case DbType.SByte:
                        case DbType.Byte:
                            colName = "intData";
                            param.Value = 1;
                            break;
                        case DbType.Int16:
                        case DbType.Int32:
                        case DbType.Int64:
                        case DbType.UInt16:
                        case DbType.UInt32:
                        case DbType.UInt64:
                            colName = "intData";
                            param.Value = 10;
                            break;
                        case DbType.Decimal:
                        case DbType.VarNumeric:
                            colName = "fixedNumericData";
                            param.Value = 10.1;
                            break;
                        case DbType.Boolean:
                            colName = "boolData";
                            param.Value = true;
                            break;
                        case DbType.Double:
                        case DbType.Single:
                            colName = "floatingNumData";
                            param.Value = 2.5;
                            break;
                        case DbType.Guid:
                        case DbType.AnsiString:
                        case DbType.String:
                        case DbType.StringFixedLength:
                            colName = "stringData";
                            param.Value = "thisIsAString";
                            break;
                        case DbType.Date:
                            colName = "dateData";
                            param.Value = DateTime.Now;
                            break;
                        case DbType.Time:
                            colName = "timeData";
                            param.Value = DateTime.Now;
                            break;
                        case DbType.DateTime:
                        case DbType.DateTime2:
                            colName = "dateTimeData";
                            param.Value = DateTime.Now;
                            break;
                        case DbType.DateTimeOffset:
                            colName = "dateTimeWithTimeZone";
                            param.Value = DateTimeOffset.Now;
                            break;
                        case DbType.Binary:
                            colName = "binaryData";
                            param.Value = Encoding.UTF8.GetBytes("BinaryData");
                            break;
                        default:
                            colName = "stringData";
                            isTypeSupported = false;
                            break;
                    }

                    if (isTypeSupported)
                    {
                        command.CommandText = $"insert into {tableName}({colName}) values(:p0)";
                        command.Parameters.Add(param);
                        var rowsInserted = await command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                        Assert.Equal(1, rowsInserted);
                    }
                    else
                    {
                        try
                        {
                            command.CommandText = $"insert into {tableName}(stringData) values(:p0)";
                            param.Value = DBNull.Value;
                            command.Parameters.Add(param);
                            await command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                        }
                        catch (DbException e) when (IsSnowflakeDbException(e))
                        {
                            Assert.Equal(270053, e.ErrorCode);
                        }
                    }
                }

                if (isTypeSupported)
                {
                    using var command = CreateCommand(conn, $"select {colName} from {tableName};");
                    using var reader = await command.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                    reader.Read();
                    Assert.False(reader.IsDBNull(0));
                }

                ExecuteNonQuery(conn, $"DELETE FROM {tableName}");
            }
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldBindValueWithSFDataTypeAsync()
    {
        // TODO(SNOW-4382591): SnowflakeDbException construction, ErrorCode and QueryId
        Skip.FutureMilestone();

        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        foreach (var type in SFDataTypeNames())
        {
            if (type is "None" or "MAP" or "VECTOR")
                continue;

            var isTypeSupported = true;
            var columns = type != "FIXED"
                ? new[] { $"data {type}", "unsupportedType VARCHAR" }
                : new[] { "data NUMBER", "unsupportedType VARCHAR" };

            var tableName = UniqueTableName();
            try
            {
                CreateOrReplaceTable(conn, tableName, columns);

                using (var command = conn.CreateCommand())
                {
                    var param = command.CreateParameter();
                    param.ParameterName = "p0";
                    SetSFDataType(param, type);
                    switch (type)
                    {
                        case "BINARY":
                            param.Value = Encoding.UTF8.GetBytes("BinaryData");
                            break;
                        case "FIXED":
                            param.Value = 10;
                            break;
                        case "BOOLEAN":
                            param.Value = true;
                            break;
                        case "DATE":
                            param.Value = DateTime.Now;
                            break;
                        case "TEXT":
                            param.Value = "thisIsAString";
                            break;
                        case "TIMESTAMP_LTZ":
                            param.Value = DateTimeOffset.Now;
                            break;
                        case "TIMESTAMP_NTZ":
                            param.Value = DateTime.Now;
                            break;
                        case "TIMESTAMP_TZ":
                            param.Value = DateTimeOffset.Now;
                            break;
                        case "TIME":
                            param.Value = DateTime.Now;
                            break;
                        case "REAL":
                            param.Value = 25.3;
                            break;
                        default:
                            isTypeSupported = false;
                            param.Value = "InvalidSFDataType";
                            break;
                    }

                    if (isTypeSupported)
                    {
                        // DbType.Object is unsupported, so the insert succeeds only when SFDataType takes precedence.
                        param.DbType = DbType.Object;
                        command.CommandText = $"insert into {tableName}(data) values(:p0)";
                        command.Parameters.Add(param);
                        var rowsInserted = await command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
                        Assert.Equal(1, rowsInserted);
                    }
                    // The server rejects the query when the parameter type is VARIANT, OBJECT or ARRAY.
                    else if (type is not ("VARIANT" or "OBJECT" or "ARRAY"))
                    {
                        command.CommandText = $"insert into {tableName}(unsupportedType) values(:p0)";
                        command.Parameters.Add(param);
                        var thrown = await Assert.ThrowsAnyAsync<DbException>(
                            () => command.ExecuteNonQueryAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);
                        AssertSnowflakeDbException(thrown, UnsupportedSnowflakeTypeErrorCode);
                    }
                }

                if (isTypeSupported)
                {
                    using var reader = ExecuteReader(conn, $"select data from {tableName};");
                    reader.Read();
                    Assert.False(reader.IsDBNull(0));
                }
            }
            finally
            {
                DropTableIfExists(conn, tableName);
            }
        }
    }

    [SnowflakeFact]
    public async Task ShouldManageParameterCollectionAsync()
    {
        Skip.OnNewDriver(
            "BD#parameter-collection-copy-to-implemented",
            "the new driver implements CopyTo and throws ArgumentException for an index past the array end");

        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        AssertParameterCollectionOperations(
            cmd,
            (collection, parameters) => Assert.Throws<NotImplementedException>(() => collection.CopyTo(parameters, 5)));
    }

    [SnowflakeFact]
    public async Task ShouldManageParameterCollectionAndRejectOutOfRangeCopyToAsync()
    {
        Skip.OnOldDriver(
            "BD#parameter-collection-copy-to-implemented",
            "the old driver throws NotImplementedException from CopyTo for any arguments");

        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        AssertParameterCollectionOperations(
            cmd,
            (collection, parameters) => Assert.Throws<ArgumentException>(() => collection.CopyTo(parameters, 5)));
    }

    [SnowflakeFact(retriesCount: RetriesCount.Thrice)]
    public async Task ShouldInsertRowsUsingStageArrayBindingAsync()
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync("poolingEnabled=false", TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(
                conn,
                tableName,
                "cola INTEGER",
                "colb STRING",
                "colc DATE",
                "cold TIME",
                "cole TIMESTAMP_NTZ",
                "colf TIMESTAMP_TZ");

            using var cmd = CreateCommand(conn, $"insert into {tableName} values (?, ?, ?, ?, ?, ?)");
            // 3 * total rows * 6 parameters must reach the stage binding threshold (65280).
            // Keep it small enough for the CSV to fit in a 32-bit (x86) test host.
            const int total = 4000;

            var arrint = new List<int>();
            for (var i = 0; i < total; i++)
            {
                arrint.Add(i * 10 + 1);
                arrint.Add(i * 10 + 2);
                arrint.Add(i * 10 + 3);
            }

            AddParameter(cmd, "1", DbType.Int16, arrint.ToArray());

            var arrstring = new List<string>();
            for (var i = 0; i < total; i++)
            {
                arrstring.Add("str1");
                arrstring.Add("str2");
                arrstring.Add("str3");
            }

            AddParameter(cmd, "2", DbType.String, arrstring.ToArray());

            var date1 = DateTime.ParseExact("2000-01-01 00:00:00.0000000", "yyyy-MM-dd HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var date2 = DateTime.ParseExact("2020-05-11 23:59:59.9999999", "yyyy-MM-dd HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var date3 = DateTime.ParseExact("2021-07-22 23:59:59.9999999", "yyyy-MM-dd HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var arrDate = new List<DateTime>();
            for (var i = 0; i < total; i++)
            {
                arrDate.Add(date1);
                arrDate.Add(date2);
                arrDate.Add(date3);
            }

            AddParameter(cmd, "3", DbType.Date, arrDate.ToArray());

            var time1 = DateTime.ParseExact("00:00:00.0000000", "HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var time2 = DateTime.ParseExact("23:59:59.9999999", "HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var time3 = DateTime.ParseExact("12:35:41.3333333", "HH:mm:ss.fffffff", CultureInfo.InvariantCulture);
            var arrTime = new List<DateTime>();
            for (var i = 0; i < total; i++)
            {
                arrTime.Add(time1);
                arrTime.Add(time2);
                arrTime.Add(time3);
            }

            AddParameter(cmd, "4", DbType.Time, arrTime.ToArray());

            var ntz1 = DateTime.ParseExact("2017-01-01 12:00:00", "yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture);
            var ntz2 = DateTime.ParseExact("2020-12-31 23:59:59", "yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture);
            var ntz3 = DateTime.ParseExact("2022-04-01 00:00:00", "yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture);
            var arrNtz = new List<DateTime>();
            for (var i = 0; i < total; i++)
            {
                arrNtz.Add(ntz1);
                arrNtz.Add(ntz2);
                arrNtz.Add(ntz3);
            }

            AddParameter(cmd, "5", DbType.DateTime2, arrNtz.ToArray());

            var tz1 = DateTimeOffset.Now;
            var tz2 = DateTimeOffset.UtcNow;
            var tz3 = new DateTimeOffset(2007, 1, 1, 12, 0, 0, new TimeSpan(4, 0, 0));
            var arrTz = new List<DateTimeOffset>();
            for (var i = 0; i < total; i++)
            {
                arrTz.Add(tz1);
                arrTz.Add(tz2);
                arrTz.Add(tz3);
            }

            AddParameter(cmd, "6", DbType.DateTimeOffset, arrTz.ToArray());

            Assert.False(BindStageExists(conn));
            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(total * 3, count);
            Assert.True(BindStageExists(conn));

            cmd.Parameters.Clear();
            cmd.CommandText = $"SELECT * FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(reader.Read());
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldInsertIntegersUsingStageArrayBindingAsync()
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync("poolingEnabled=false", TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(conn, tableName, "cola INTEGER");

            using var cmd = CreateCommand(conn, $"insert into {tableName} values (?)");
            const int total = 70000;

            var arrint = new List<int>();
            for (var i = 0; i < total; i++)
                arrint.Add(i);

            AddParameter(cmd, "1", DbType.Int16, arrint.ToArray());

            Assert.False(BindStageExists(conn));
            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(70000, count);
            Assert.True(BindStageExists(conn));

            cmd.CommandText = $"SELECT * FROM {tableName}";
            using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(reader.Read());
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeTheory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ShouldStoreStageBoundTimestampLtzLikeInlineBoundInEveryTimestampColumnAsync(bool honorSessionTimezone)
    {
        if (!honorSessionTimezone)
            Skip.OnOldDriver("BD#stage-bound-timestamp-ltz-uses-session-time-zone", "by default the old driver stages TIMESTAMP_LTZ values in the machine time zone");

        const int StageBindingThreshold = 65280;
        const int ColumnCount = 3;
        DateTimeOffset[] values =
        [
            new(2023, 3, 15, 13, 17, 29, 207, TimeSpan.FromHours(5)),
            new(1969, 12, 31, 23, 0, 0, TimeSpan.FromMinutes(-330)),
            new(2024, 2, 29, 0, 0, 0, TimeSpan.Zero),
        ];
        var stagedRows = Enumerable.Repeat(values, (StageBindingThreshold / (values.Length * ColumnCount)) + 1).SelectMany(rows => rows).ToArray();
        var inlineTable = UniqueTableName();
        var stagedTable = UniqueTableName();
        using var conn = await OpenConnectionAsync($"poolingEnabled=false;HonorSessionTimezone={(honorSessionTimezone ? "true" : "false")}", TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, "alter session set TIMEZONE = 'America/Los_Angeles'");
            CreateOrReplaceTable(conn, inlineTable, "ntz TIMESTAMP_NTZ", "ltz TIMESTAMP_LTZ", "tz TIMESTAMP_TZ");
            CreateOrReplaceTable(conn, stagedTable, "ntz TIMESTAMP_NTZ", "ltz TIMESTAMP_LTZ", "tz TIMESTAMP_TZ");

            InsertTimestampLtzIntoEveryColumn(conn, inlineTable, values);
            Assert.False(BindStageExists(conn));
            InsertTimestampLtzIntoEveryColumn(conn, stagedTable, stagedRows);
            Assert.True(BindStageExists(conn));

            var inline = DistinctTimestampTexts(conn, inlineTable);
            Assert.Equal(values.Length, inline.Count);
            Assert.Equal(inline, DistinctTimestampTexts(conn, stagedTable));
        }
        finally
        {
            DropTableIfExists(conn, inlineTable);
            DropTableIfExists(conn, stagedTable);
        }
    }

    [SnowflakeTheory]
    [MemberData(nameof(BindingCases))]
    public async Task ShouldStoreBoundScalarValueAsync(string columnType, string selectExpression, DbType dbType, object value, string expected)
    {
        await AssertValueIsStoredAsync(columnType, selectExpression, dbType, value, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldStoreCharArrayAsItsTypeNameAsync()
    {
        Skip.OnNewDriver("BD#char-array-parameter-binds-its-characters", "the new driver binds the characters");

        await AssertValueIsStoredAsync("VARCHAR", "c", DbType.StringFixedLength, new[] { 'a', 'b' }, "System.Char[]", TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldStoreCharArrayAsItsCharactersAsync()
    {
        Skip.OnOldDriver("BD#char-array-parameter-binds-its-characters", "the old driver binds the type name");

        await AssertValueIsStoredAsync("VARCHAR", "c", DbType.StringFixedLength, new[] { 'a', 'b' }, "ab", TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldStoreValueWithoutTextFormAsItsTypeNameAsync()
    {
        Skip.OnNewDriver("BD#text-parameter-rejects-value-without-text-form", "the new driver rejects the value");

        await AssertValueIsStoredAsync("VARCHAR", "c", DbType.String, new byte[] { 1, 2 }, "System.Byte[]", TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldRejectValueWithoutTextFormAsync()
    {
        Skip.OnOldDriver("BD#text-parameter-rejects-value-without-text-form", "the old driver binds the type name");

        await AssertInsertIsRejectedAsync("VARCHAR", DbType.String, new byte[] { 1, 2 }, InvalidDataConversionErrorCode, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldRejectTimeSpanForTimeParameterAsync()
    {
        Skip.OnNewDriver("BD#time-parameter-accepts-time-span", "the new driver binds the time of day");

        await AssertInsertIsRejectedAsync("TIME(9)", DbType.Time, new TimeSpan(13, 45, 30), InvalidDataConversionErrorCode, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldStoreTimeSpanAsTimeOfDayAsync()
    {
        Skip.OnOldDriver("BD#time-parameter-accepts-time-span", "the old driver rejects a TimeSpan");

        var timeOfDay = new TimeSpan(13, 45, 30) + TimeSpan.FromTicks(1234567);
        await AssertValueIsStoredAsync("TIME(9)", "TO_VARCHAR(c, 'HH24:MI:SS.FF9')", DbType.Time, timeOfDay, "13:45:30.123456700", TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BindingCases))]
    public async Task ShouldStoreEachArrayElementAsARowAsync(string columnType, string selectExpression, DbType dbType, object value, string expected)
    {
        await AssertRowsAreStoredAsync(columnType, selectExpression, dbType, new[] { 1, 2 }, new[] { value, null }, [expected, null], TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("NUMBER(38,0)", DbType.Int64)]
    [InlineData("NUMBER(10,2)", DbType.Decimal)]
    [InlineData("DOUBLE", DbType.Double)]
    [InlineData("BOOLEAN", DbType.Boolean)]
    [InlineData("VARCHAR", DbType.String)]
    [InlineData("BINARY", DbType.Binary)]
    [InlineData("DATE", DbType.Date)]
    [InlineData("TIME(9)", DbType.Time)]
    [InlineData("TIMESTAMP_NTZ(9)", DbType.DateTime)]
    [InlineData("TIMESTAMP_TZ(9)", DbType.DateTimeOffset)]
    public async Task ShouldStoreBoundNullAndDbNullAsSqlNullAsync(string columnType, DbType dbType)
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            await CreateOrReplaceTableAsync(conn, tableName, $"c {columnType}", TestContext.Current.CancellationToken).ConfigureAwait(false);
            using var insert = CreateCommand(conn, $"insert into {tableName} values (?), (?)");
            AddParameter(insert, "1", dbType, null);
            AddParameter(insert, "2", dbType, DBNull.Value);

            var count = await insert.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.Equal(2, count);
            using var reader = await ExecuteReaderAsync(conn, $"select count(*) from {tableName} where c is null", TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.Equal(2, reader.GetInt64(0));
        }
        finally
        {
            await DropTableIfExistsAsync(conn, tableName, TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeTheory]
    [MemberData(nameof(ServerConvertedTextCases))]
    public async Task ShouldLetTheServerConvertAValueOfAnotherClrTypeAsync(string columnType, string selectExpression, DbType dbType, object value, string expected)
    {
        await AssertValueIsStoredAsync(columnType, selectExpression, dbType, value, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReportTheServerErrorWhenItCannotConvertTheBoundTextAsync()
    {
        await AssertInsertIsRejectedAsync("NUMBER(10,0)", DbType.Decimal, "not a number", InvalidBindValueErrorCode, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(SnowflakeTypeOverrideCases))]
    public async Task ShouldStoreValueAsTheSnowflakeTypeSetOnTheParameterAsync(string columnType, string selectExpression, string sfDataType, object value, string expected)
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            await CreateOrReplaceTableAsync(conn, tableName, $"c {columnType}", TestContext.Current.CancellationToken).ConfigureAwait(false);
            using var insert = CreateCommand(conn, $"insert into {tableName} values (?)");
            var parameter = AddParameter(insert, "1", DbType.String, value);
            SnowflakeParameterType.Set(parameter, sfDataType);

            var count = await insert.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

            Assert.Equal(1, count);
            using var reader = await ExecuteReaderAsync(conn, $"select {selectExpression} from {tableName}", TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
            Assert.Equal(expected, reader.GetString(0));
        }
        finally
        {
            await DropTableIfExistsAsync(conn, tableName, TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task ShouldDescribeQueryWithBoundParametersWithoutReturningRowsAsync()
    {
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var cmd = CreateCommand(conn, "select ?::NUMBER(10,2) as AMOUNT, ?::VARCHAR as LABEL");
        AddParameter(cmd, "1", DbType.Decimal, 12.34m);
        AddParameter(cmd, "2", DbType.String, "text");

        using var reader = await cmd.ExecuteReaderAsync(CommandBehavior.SchemaOnly, TestContext.Current.CancellationToken).ConfigureAwait(false);

        var table = reader.GetSchemaTable();
        Assert.NotNull(table);
        Assert.Equal(["AMOUNT", "LABEL"], table.Rows.Cast<DataRow>().Select(row => (string)row[SchemaTableColumn.ColumnName]));
        Assert.False(reader.HasRows);
    }

    [SnowflakeFact]
    public async Task ShouldBindSimpleValueWithoutExplicitDbTypeAsync()
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(conn, tableName, "cola INTEGER");

            using var cmd = CreateCommand(conn, $"insert into {tableName} values (?)");
            var p1 = cmd.CreateParameter();
            p1.ParameterName = "1";
            p1.Value = 1;
            cmd.Parameters.Add(p1);

            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(1, count);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldBindArrayValueWithoutExplicitDbTypeAsync()
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            CreateOrReplaceTable(conn, tableName, "cola INTEGER");

            using var cmd = CreateCommand(conn, $"insert into {tableName} values (?)");
            var p1 = cmd.CreateParameter();
            p1.ParameterName = "1";
            p1.Value = new[] { 1, 2, 3 };
            cmd.Parameters.Add(p1);

            var count = await cmd.ExecuteNonQueryAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
            Assert.Equal(3, count);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeTheory]
    [InlineData(DbType.Int32)]
    [InlineData(DbType.Object)]
    public async Task ShouldRejectAnEmptyArrayAsAnUnsupportedDataTypeAsync(DbType dbType)
    {
        await AssertInsertIsRejectedAsync("INTEGER", dbType, Array.Empty<int>(), UnsupportedDataTypeErrorCode, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("DATE", null, DbType.Date, FormatYmd, null)]
    [InlineData("TIME", null, DbType.Time, FormatHms, null)]
    [InlineData("TIME", 6, DbType.Time, FormatHmsf, null)]
    [InlineData("TIMESTAMP_NTZ", 6, DbType.DateTime, FormatYmdHms, null)]
    [InlineData("TIMESTAMP_TZ", 6, DbType.DateTimeOffset, FormatYmdHmsZ, null)]
    [InlineData("TIMESTAMP_LTZ", 6, DbType.DateTimeOffset, FormatYmdHmsZ, null)]
    [InlineData("TIMESTAMP_LTZ", 6, DbType.DateTimeOffset, FormatYmdHmsZ, "Europe/Warsaw")]
    [InlineData("TIMESTAMP_LTZ", 6, DbType.DateTimeOffset, FormatYmdHmsZ, "Asia/Tokyo")]
    public async Task ShouldBindDateTimeAsync(
        string columnType,
        int? columnPrecision,
        DbType bindingType,
        string comparisonFormat,
        string? timeZone)
    {
        // TODO(SNOW-4483010): DATE, TIME and TIMESTAMP result conversion
        Skip.FutureMilestone();

        string[] timestamps =
        {
            "2023/03/15 13:17:29.207 +05:00",
            "9999/12/30 23:24:25.987 +07:00",
            "0001/01/02 02:06:07.000 -04:00",
        };
        var expected = ExpectedTimestamps.From(timestamps, columnType);
        var columnWithPrecision = columnPrecision != null ? $"{columnType}({columnPrecision})" : columnType;
        const int bindingThreshold = 65280; // when exceeded enforces bindings via file on stage
        const int smallBatchRowCount = 2;
        const int bigBatchRowCount = bindingThreshold / 2;

        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync("poolingEnabled=false", TestContext.Current.CancellationToken).ConfigureAwait(false);
        try
        {
            ExecuteNonQuery(conn, $"alter session set DOTNET_QUERY_RESULT_FORMAT = {ResultFormat}");
            if (!string.IsNullOrEmpty(timeZone))
                ExecuteNonQuery(conn, $"alter session set TIMEZONE = '{timeZone}'");

            var columns = new List<string> { "id number(10,0) not null primary key" };
            var sqlColumns = "id";
            var sqlValues = "?";
            for (var i = 1; i <= timestamps.Length; ++i)
            {
                columns.Add($"ts_{i} {columnWithPrecision}");
                sqlColumns += $",ts_{i}";
                sqlValues += ",?";
            }

            CreateOrReplaceTable(conn, tableName, columns.ToArray());

            var sqlInsert = $"insert into {tableName} ({sqlColumns}) values ({sqlValues})";
            InsertSingleRecord(conn, sqlInsert, bindingType, 1, expected);
            InsertMultipleRecords(conn, sqlInsert, bindingType, 2, expected, smallBatchRowCount, false);
            InsertMultipleRecords(conn, sqlInsert, bindingType, smallBatchRowCount + 2, expected, bigBatchRowCount, true);

            var row = 0;
            using (var reader = ExecuteReader(conn, $"select {sqlColumns} from {tableName} order by id"))
            {
                while (reader.Read())
                {
                    ++row;
                    Assert.Equal(row, reader.GetInt32(0));

                    for (var i = 0; i < timestamps.Length; ++i)
                        expected.AssertEqual(reader.GetValue(i + 1), comparisonFormat, i);
                }
            }

            Assert.Equal(1 + smallBatchRowCount + bigBatchRowCount, row);
        }
        finally
        {
            DropTableIfExists(conn, tableName);
        }
    }

    [SnowflakeTheory]
    [InlineData(ParameterDirection.Output)]
    [InlineData(ParameterDirection.InputOutput)]
    [InlineData(ParameterDirection.ReturnValue)]
    public async Task ShouldRejectParameterDirectionOtherThanInputAsync(ParameterDirection direction)
    {
        // TODO(SNOW-4382591): the new driver accepts any direction and binds the value as input
        Skip.FutureMilestone();

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var parameter = command.CreateParameter();

        // When
        var thrown = Assert.ThrowsAny<DbException>(() => parameter.Direction = direction);

        // Then
        AssertSnowflakeDbException(thrown, UnsupportedFeatureErrorCode);
        Assert.Equal(ParameterDirection.Input, parameter.Direction);
    }

    [SnowflakeFact]
    public async Task ShouldRejectParameterOfAnotherProviderAsync()
    {
        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var otherProviderParameter = new OtherProviderParameter();

        // When
        var thrown = Assert.ThrowsAny<DbException>(() => command.Parameters.Add(otherProviderParameter));

        // Then
        AssertSnowflakeDbException(thrown, UnsupportedFeatureErrorCode);
        Assert.Empty(command.Parameters);
        Assert.False(command.Parameters.Contains(otherProviderParameter));
        Assert.Equal(-1, command.Parameters.IndexOf(otherProviderParameter));
    }

    [SnowflakeFact]
    public async Task ShouldThrowFromParameterCollectionSyncRootAsync()
    {
        Skip.OnNewDriver("BD#parameter-collection-sync-root-implemented", "the new driver returns a lock object from SyncRoot");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();

        // When
        var syncRoot = () => command.Parameters.SyncRoot;

        // Then
        Assert.Throws<NotImplementedException>(syncRoot);
    }

    [SnowflakeFact]
    public async Task ShouldReturnParameterCollectionSyncRootAsync()
    {
        Skip.OnOldDriver("BD#parameter-collection-sync-root-implemented", "the old driver throws NotImplementedException from SyncRoot");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();

        // When
        var syncRoot = command.Parameters.SyncRoot;

        // Then
        Assert.NotNull(syncRoot);
        Assert.Same(syncRoot, command.Parameters.SyncRoot);
    }

    [SnowflakeFact]
    public async Task ShouldReadNullParameterNameAsNullAsync()
    {
        Skip.OnNewDriver("BD#parameter-name-never-null", "the new driver reads a null parameter name as an empty string");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var parameter = command.CreateParameter();

        // When
        parameter.ParameterName = null;

        // Then
        Assert.Null(parameter.ParameterName);
    }

    [SnowflakeFact]
    public async Task ShouldReadNullParameterNameAsEmptyAsync()
    {
        Skip.OnOldDriver("BD#parameter-name-never-null", "the old driver reads a null parameter name as null");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var parameter = command.CreateParameter();

        // When
        parameter.ParameterName = null;

        // Then
        Assert.Equal(string.Empty, parameter.ParameterName);
    }

    [SnowflakeFact]
    public async Task ShouldThrowWhenRemovingParameterNameNotInCollectionAsync()
    {
        Skip.OnNewDriver("BD#parameter-collection-remove-at-unknown-name-ignored", "the new driver leaves the collection unchanged");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        AddParameter(command, "1", DbType.Int32, 1);

        // When
        var removeAt = () => command.Parameters.RemoveAt("2");

        // Then
        Assert.Throws<ArgumentOutOfRangeException>(removeAt);
        Assert.Single(command.Parameters);
    }

    [SnowflakeFact]
    public async Task ShouldIgnoreParameterNameNotInCollectionOnRemoveAsync()
    {
        Skip.OnOldDriver("BD#parameter-collection-remove-at-unknown-name-ignored", "the old driver throws ArgumentOutOfRangeException");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        AddParameter(command, "1", DbType.Int32, 1);

        // When
        command.Parameters.RemoveAt("2");

        // Then
        Assert.Single(command.Parameters);
    }

    [SnowflakeFact]
    public async Task ShouldExposeParameterCollectionThatCanBeSubclassedAsync()
    {
        Skip.OnNewDriver("BD#parameter-collection-sealed", "the new driver's parameter collection is sealed");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();

        // When
        var collectionType = command.Parameters.GetType();

        // Then
        Assert.False(collectionType.IsSealed);
    }

    [SnowflakeFact]
    public async Task ShouldExposeSealedParameterCollectionAsync()
    {
        Skip.OnOldDriver("BD#parameter-collection-sealed", "the old driver's parameter collection is not sealed");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();

        // When
        var collectionType = command.Parameters.GetType();

        // Then
        Assert.True(collectionType.IsSealed);
    }

    [SnowflakeFact]
    public async Task ShouldThrowFromDbTypeOfValueWithUnmappedClrTypeAsync()
    {
        Skip.OnNewDriver("BD#parameter-db-type-of-unknown-clr-type-is-object", "the new driver infers DbType.Object");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var parameter = command.CreateParameter();
        parameter.Value = new List<int> { 1 };

        // When
        Action readDbType = () => _ = parameter.DbType;

        // Then
        Assert.Throws<KeyNotFoundException>(readDbType);
    }

    [SnowflakeFact]
    public async Task ShouldInferObjectDbTypeOfValueWithUnmappedClrTypeAsync()
    {
        Skip.OnOldDriver("BD#parameter-db-type-of-unknown-clr-type-is-object", "the old driver throws KeyNotFoundException");

        // Given
        using var conn = await OpenConnectionAsync(null, TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var command = conn.CreateCommand();
        var parameter = command.CreateParameter();

        // When
        parameter.Value = new List<int> { 1 };

        // Then
        Assert.Equal(DbType.Object, parameter.DbType);
    }

    private static void InsertSingleRecord(
        ISnowflakeDbConnection conn,
        string sqlInsert,
        DbType binding,
        int identifier,
        ExpectedTimestamps ts)
    {
        using var insert = CreateCommand(conn, sqlInsert);
        AddParameter(insert, "1", DbType.Int32, identifier);
        if (ExpectedTimestamps.IsOffsetType(ts.ColumnType))
        {
            var dateTimeOffsets = ts.GetDateTimeOffsets();
            for (var i = 0; i < dateTimeOffsets.Length; ++i)
            {
                var parameter = AddParameter(insert, ParameterName(i + 2), binding, dateTimeOffsets[i]);
                SetSFDataType(parameter, ts.ColumnType);
            }
        }
        else
        {
            var dateTimes = ts.GetDateTimes();
            for (var i = 0; i < dateTimes.Length; ++i)
                AddParameter(insert, ParameterName(i + 2), binding, dateTimes[i]);
        }

        Assert.False(BindStageExists(conn));
        var rowsAffected = insert.ExecuteNonQuery();

        Assert.Equal(1, rowsAffected);
        Assert.False(BindStageExists(conn));
    }

    private static void InsertMultipleRecords(
        ISnowflakeDbConnection conn,
        string sqlInsert,
        DbType binding,
        int initialIdentifier,
        ExpectedTimestamps ts,
        int rowsCount,
        bool shouldUseBinding)
    {
        using var insert = CreateCommand(conn, sqlInsert);
        AddParameter(insert, "1", DbType.Int32, Enumerable.Range(initialIdentifier, rowsCount).ToArray());
        if (ExpectedTimestamps.IsOffsetType(ts.ColumnType))
        {
            var dateTimeOffsets = ts.GetDateTimeOffsets();
            for (var i = 0; i < dateTimeOffsets.Length; ++i)
            {
                var parameterValue = Enumerable.Repeat(dateTimeOffsets[i], rowsCount).ToArray();
                var parameter = AddParameter(insert, ParameterName(i + 2), binding, parameterValue);
                SetSFDataType(parameter, ts.ColumnType);
            }
        }
        else
        {
            var dateTimes = ts.GetDateTimes();
            for (var i = 0; i < dateTimes.Length; ++i)
            {
                var parameterValue = Enumerable.Repeat(dateTimes[i], rowsCount).ToArray();
                AddParameter(insert, ParameterName(i + 2), binding, parameterValue);
            }
        }

        Assert.False(BindStageExists(conn));
        var rowsAffected = insert.ExecuteNonQuery();

        Assert.Equal(rowsCount, rowsAffected);
        Assert.Equal(shouldUseBinding, BindStageExists(conn));
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(
        string? connectionParameters,
        CancellationToken cancellationToken)
    {
        var conn = connectionParameters == null
            ? Fixture.Factory.Create(Output)
            : Fixture.Factory.Create(
                Output,
                $"{Fixture.Factory.Create(Output).ConnectionString.TrimEnd(';')};{connectionParameters}");
        await conn.OpenAsync(cancellationToken).ConfigureAwait(false);
        return conn;
    }

    private static string UniqueTableName() => $"{TablePrefix}_{Guid.NewGuid():N}";

    private static string ParameterName(int index) => index.ToString(CultureInfo.InvariantCulture);

    private static void CreateOrReplaceTable(ISnowflakeDbConnection conn, string tableName, params string[] columns) =>
        ExecuteNonQuery(conn, $"CREATE OR REPLACE TABLE {tableName}({string.Join(", ", columns)})");

    private static void DropTableIfExists(ISnowflakeDbConnection conn, string tableName) =>
        ExecuteNonQuery(conn, $"DROP TABLE IF EXISTS {tableName}");

    private Task AssertValueIsStoredAsync(
        string columnType,
        string selectExpression,
        DbType dbType,
        object value,
        string expected,
        CancellationToken cancellationToken) =>
        AssertRowsAreStoredAsync(columnType, selectExpression, dbType, 1, value, [expected], cancellationToken);

    private async Task AssertRowsAreStoredAsync(
        string columnType,
        string selectExpression,
        DbType dbType,
        object ids,
        object values,
        IReadOnlyList<string?> expected,
        CancellationToken cancellationToken)
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, cancellationToken).ConfigureAwait(false);
        try
        {
            await CreateOrReplaceTableAsync(conn, tableName, $"id NUMBER, c {columnType}", cancellationToken).ConfigureAwait(false);
            using var insert = CreateCommand(conn, $"insert into {tableName} values (?, ?)");
            AddParameter(insert, "1", DbType.Int32, ids);
            AddParameter(insert, "2", dbType, values);

            var count = await insert.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);

            Assert.Equal(expected.Count, count);
            using var reader = await ExecuteReaderAsync(conn, $"select {selectExpression} from {tableName} order by id", cancellationToken).ConfigureAwait(false);
            foreach (var row in expected)
            {
                Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
                if (row is null)
                    Assert.True(reader.IsDBNull(0));
                else
                    Assert.Equal(row, reader.GetString(0));
            }

            Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        }
        finally
        {
            await DropTableIfExistsAsync(conn, tableName, cancellationToken).ConfigureAwait(false);
        }
    }

    private async Task AssertInsertIsRejectedAsync(
        string columnType,
        DbType dbType,
        object value,
        int errorCode,
        CancellationToken cancellationToken)
    {
        var tableName = UniqueTableName();
        using var conn = await OpenConnectionAsync(null, cancellationToken).ConfigureAwait(false);
        try
        {
            await CreateOrReplaceTableAsync(conn, tableName, $"c {columnType}", cancellationToken).ConfigureAwait(false);
            using var insert = CreateCommand(conn, $"insert into {tableName} values (?)");
            AddParameter(insert, "1", dbType, value);

            var thrown = await Assert.ThrowsAnyAsync<DbException>(() => insert.ExecuteNonQueryAsync(cancellationToken)).ConfigureAwait(false);

            AssertSnowflakeDbException(thrown, errorCode);
        }
        finally
        {
            await DropTableIfExistsAsync(conn, tableName, cancellationToken).ConfigureAwait(false);
        }
    }

    private static Task CreateOrReplaceTableAsync(ISnowflakeDbConnection conn, string tableName, string column, CancellationToken cancellationToken) =>
        ExecuteNonQueryAsync(conn, $"CREATE OR REPLACE TABLE {tableName}({column})", cancellationToken);

    private static Task DropTableIfExistsAsync(ISnowflakeDbConnection conn, string tableName, CancellationToken cancellationToken) =>
        ExecuteNonQueryAsync(conn, $"DROP TABLE IF EXISTS {tableName}", cancellationToken);

    private static DbCommand CreateCommand(ISnowflakeDbConnection connection, string commandText)
    {
        var command = connection.CreateCommand();
        command.CommandText = commandText;
        return command;
    }

    private static int ExecuteNonQuery(ISnowflakeDbConnection connection, string commandText)
    {
        using var command = CreateCommand(connection, commandText);
        return command.ExecuteNonQuery();
    }

    private static DbDataReader ExecuteReader(ISnowflakeDbConnection connection, string commandText)
    {
        var command = CreateCommand(connection, commandText);
        return command.ExecuteReader();
    }

    private static async Task ExecuteNonQueryAsync(ISnowflakeDbConnection connection, string commandText, CancellationToken cancellationToken)
    {
        using var command = CreateCommand(connection, commandText);
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
    }

    private static Task<DbDataReader> ExecuteReaderAsync(ISnowflakeDbConnection connection, string commandText, CancellationToken cancellationToken)
    {
        var command = CreateCommand(connection, commandText);
        return command.ExecuteReaderAsync(cancellationToken);
    }

    private static DbParameter AddParameter(DbCommand command, string name, DbType dbType, object? value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = dbType;
        parameter.Value = value;
        command.Parameters.Add(parameter);
        return parameter;
    }

    private static void AssertParameterCollectionOperations(
        DbCommand cmd,
        Action<DbParameterCollection, Array> assertCopyTo)
    {
        var p1 = cmd.CreateParameter();
        p1.ParameterName = "1";
        p1.DbType = DbType.Int16;
        p1.Value = 1;

        var p2 = cmd.CreateParameter();
        p2.ParameterName = "2";
        p1.DbType = DbType.Int16;
        p2.Value = 2;

        var p3 = cmd.CreateParameter();
        p2.ParameterName = "2";
        p1.DbType = DbType.Int16;
        p2.Value = 2;

        var parameters = Array.CreateInstance(typeof(IDbDataParameter), 3);
        parameters.SetValue(p1, 0);
        parameters.SetValue(p2, 1);
        parameters.SetValue(p3, 2);

        cmd.Parameters.AddRange(parameters);
        assertCopyTo(cmd.Parameters, parameters);

        Assert.Equal(3, cmd.Parameters.Count);
        Assert.True(cmd.Parameters.Contains(p2));
        Assert.True(cmd.Parameters.Contains("2"));
        Assert.Equal(1, cmd.Parameters.IndexOf(p2));
        Assert.Equal(1, cmd.Parameters.IndexOf("2"));

        cmd.Parameters.Remove(p2);
        Assert.Equal(2, cmd.Parameters.Count);
        Assert.Same(p1, cmd.Parameters[0]);

        cmd.Parameters.RemoveAt(0);
        Assert.Same(p3, cmd.Parameters[0]);

        cmd.Parameters.Clear();
        Assert.Empty(cmd.Parameters);
    }

    private static string[] SFDataTypeNames() => Enum.GetNames(typeof(OldSFDataType));

    private static void SetSFDataType(DbParameter parameter, string sfDataType)
    {
        SnowflakeParameterType.Set(parameter, sfDataType);
    }

    private static bool BindStageExists(ISnowflakeDbConnection conn)
    {
        using var reader = ExecuteReader(conn, "show stages like 'SYSTEM$BIND'");
        return reader.Read();
    }

    private static void InsertTimestampLtzIntoEveryColumn(ISnowflakeDbConnection conn, string tableName, DateTimeOffset[] rows)
    {
        using var insert = CreateCommand(conn, $"insert into {tableName} values (?, ?, ?)");
        foreach (var name in new[] { "1", "2", "3" })
            SetSFDataType(AddParameter(insert, name, DbType.DateTimeOffset, rows), "TIMESTAMP_LTZ");

        Assert.Equal(rows.Length, insert.ExecuteNonQuery());
    }

    private static List<string> DistinctTimestampTexts(ISnowflakeDbConnection conn, string tableName)
    {
        const string Format = "YYYY-MM-DD HH24:MI:SS.FF7";
        const string FormatWithOffset = "YYYY-MM-DD HH24:MI:SS.FF7 TZH:TZM";
        using var reader = ExecuteReader(
            conn,
            $"select distinct to_varchar(ntz, '{Format}'), to_varchar(ltz, '{FormatWithOffset}'), to_varchar(tz, '{FormatWithOffset}') from {tableName} order by 1");
        var texts = new List<string>();
        while (reader.Read())
            texts.Add($"{reader.GetString(0)} | {reader.GetString(1)} | {reader.GetString(2)}");

        return texts;
    }

    private static bool IsSnowflakeDbException(Exception exception) =>
        exception is OldSnowflakeDbException or NewSnowflakeDbException;

    private static void AssertSnowflakeDbException(DbException thrown, int errorCode)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var old = Assert.IsType<OldSnowflakeDbException>(thrown);
            Assert.Equal(errorCode, old.ErrorCode);
        }
        else
        {
            var current = Assert.IsAssignableFrom<NewSnowflakeDbException>(thrown);
            Assert.Equal(errorCode, current.ErrorCode);
        }
    }

    private sealed class ExpectedTimestamps
    {
        private const string ParseFormat = "yyyy/MM/dd HH:mm:ss.fff zzz";
        private readonly DateTime[]? _expectedDateTimes;
        private readonly DateTimeOffset[]? _expectedDateTimeOffsets;

        private ExpectedTimestamps(string columnType, DateTime[]? dateTimes, DateTimeOffset[]? dateTimeOffsets)
        {
            ColumnType = columnType;
            _expectedDateTimes = dateTimes;
            _expectedDateTimeOffsets = dateTimeOffsets;
        }

        public string ColumnType { get; }

        public static ExpectedTimestamps From(string[] timestampsWithTimeZone, string columnType)
        {
            if (IsOffsetType(columnType))
            {
                var dateTimeOffsets = timestampsWithTimeZone
                    .Select(ts => DateTimeOffset.ParseExact(ts, ParseFormat, CultureInfo.InvariantCulture))
                    .ToArray();
                return new ExpectedTimestamps(columnType, null, dateTimeOffsets);
            }

            var dateTimes = timestampsWithTimeZone
                .Select(ts => DateTime.ParseExact(ts, ParseFormat, CultureInfo.InvariantCulture))
                .ToArray();
            return new ExpectedTimestamps(columnType, dateTimes, null);
        }

        public static bool IsOffsetType(string columnType) => columnType is "TIMESTAMP_LTZ" or "TIMESTAMP_TZ";

        public void AssertEqual(object actual, string comparisonFormat, int index)
        {
            switch (ColumnType)
            {
                case "TIMESTAMP_TZ":
                    Assert.Equal(
                        GetDateTimeOffsets()[index].ToString(comparisonFormat, CultureInfo.InvariantCulture),
                        ((DateTimeOffset)actual).ToString(comparisonFormat, CultureInfo.InvariantCulture));
                    break;
                case "TIMESTAMP_LTZ":
                    Assert.Equal(
                        GetDateTimeOffsets()[index].ToUniversalTime().ToString(comparisonFormat, CultureInfo.InvariantCulture),
                        ((DateTimeOffset)actual).ToUniversalTime().ToString(comparisonFormat, CultureInfo.InvariantCulture));
                    break;
                default:
                    Assert.Equal(
                        GetDateTimes()[index].ToString(comparisonFormat, CultureInfo.InvariantCulture),
                        ((DateTime)actual).ToString(comparisonFormat, CultureInfo.InvariantCulture));
                    break;
            }
        }

        public DateTime[] GetDateTimes()
        {
            Assert.NotNull(_expectedDateTimes);
            return _expectedDateTimes;
        }

        public DateTimeOffset[] GetDateTimeOffsets()
        {
            Assert.NotNull(_expectedDateTimeOffsets);
            return _expectedDateTimeOffsets;
        }
    }

    private sealed class OtherProviderParameter : DbParameter
    {
        public override DbType DbType { get; set; }

        public override ParameterDirection Direction { get; set; }

        public override bool IsNullable { get; set; }

        [AllowNull]
        public override string ParameterName { get; set; } = string.Empty;

        public override int Size { get; set; }

        [AllowNull]
        public override string SourceColumn { get; set; } = string.Empty;

        public override bool SourceColumnNullMapping { get; set; }

        public override object? Value { get; set; }

        public override void ResetDbType()
        {
        }
    }
}
