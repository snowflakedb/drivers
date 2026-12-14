using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public class TimestampTzTest : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    public TimestampTzTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: should cast timestamp_tz values to appropriate type
    [SnowflakeFact]
    public async Task ShouldCastTimestampTzValuesToAppropriateTypeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT '2024-01-15 10:30:00 +05:00'::TIMESTAMP_TZ" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT '2024-01-15 10:30:00 +05:00'::TIMESTAMP_TZ";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All values should be returned as appropriate type
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(typeof(DateTimeOffset), reader.GetFieldType(0));
        var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
        Assert.Equal(new DateTimeOffset(2024, 1, 15, 10, 30, 0, TimeSpan.FromHours(5)), value);

        // And Values should have timezone info
        Assert.Equal(TimeSpan.FromHours(5), value.Offset);
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario Outline: should select timestamp_tz <values>
    [SnowflakeTheory]
    [MemberData(nameof(SelectTimestampTzData))]
    public async Task ShouldSelectTimestampTzValuesAsync(string values, string queryValues, DateTimeOffset[] expectedValues)
    {
        _ = values; // used for test display name only
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT <query_values>" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {queryValues}";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain timestamps <expected_values>
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        for (var i = 0; i < expectedValues.Length; i++)
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(i));
            Assert.Equal(expectedValues[i], value);

            // And Values should have timezone info
            Assert.Equal(expectedValues[i].Offset, value.Offset);
        }
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    public static IEnumerable<object[]> SelectTimestampTzData()
    {
        yield return [
            "basic",
            "'2024-01-15 10:30:00 +05:00'::TIMESTAMP_TZ, '2024-06-20 14:45:30 -08:00'::TIMESTAMP_TZ",
            new[] { At(2024, 1, 15, 10, 30, 0, 5), At(2024, 6, 20, 14, 45, 30, -8) }
        ];
        yield return [
            "epoch",
            "'1970-01-01 00:00:00 +00:00'::TIMESTAMP_TZ",
            new[] { At(1970, 1, 1, 0, 0, 0, 0) }
        ];
        yield return [
            "microseconds",
            "'2024-01-15 10:30:00.123456 +05:00'::TIMESTAMP_TZ",
            new[] { At(2024, 1, 15, 10, 30, 0, 5).AddTicks(1_234_560) }
        ];
    }

    // Scenario: should select sub-second timestamp_tz values before epoch
    [SnowflakeFact]
    public async Task ShouldSelectSubSecondTimestampTzValuesBeforeEpochAsync()
    {
        var oldJson = ResultFormatLane.IsJson
            && (!BehaviorDifference.NewDriverOnly("BD#timestamp-tz-before-epoch-rounds-down-below-a-tick") || OldConversionsFlag.IsEnabled);
        var expected = oldJson
            ? At(1970, 1, 1, 0, 0, 0, 0)
            : At(1969, 12, 31, 23, 59, 59, 0).AddTicks(9_999_999);
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Sub-second timestamp_tz values before the epoch are selected
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT '1969-12-31 23:59:59.999999999 +00:00'::TIMESTAMP_TZ(9), '1969-12-31 23:59:58.5 +00:00'::TIMESTAMP_TZ(3)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain the expected sub-second values before the epoch
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(expected, reader.GetFieldValue<DateTimeOffset>(0));
        Assert.Equal(At(1969, 12, 31, 23, 59, 58, 0).AddMilliseconds(500), reader.GetFieldValue<DateTimeOffset>(1));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should preserve timezone offset for timestamp_tz
    [SnowflakeFact]
    public async Task ShouldPreserveTimezoneOffsetForTimestampTzAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT '2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ, '2024-01-15 10:30:00 -08:00'::TIMESTAMP_TZ, '2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ, '2024-01-15 10:30:00 +04:30'::TIMESTAMP_TZ, '2024-01-15 10:30:00 -02:30'::TIMESTAMP_TZ" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT '2024-01-15 10:30:00 +05:30'::TIMESTAMP_TZ, '2024-01-15 10:30:00 -08:00'::TIMESTAMP_TZ, '2024-01-15 10:30:00 +00:00'::TIMESTAMP_TZ, '2024-01-15 10:30:00 +04:30'::TIMESTAMP_TZ, '2024-01-15 10:30:00 -02:30'::TIMESTAMP_TZ";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should preserve offsets [+05:30, -08:00, +00:00, +04:30, -02:30]
        TimeSpan[] offsets =
        [
            new(5, 30, 0),
            new(-8, 0, 0),
            TimeSpan.Zero,
            new(4, 30, 0),
            new(-2, -30, 0)
        ];
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        for (var i = 0; i < offsets.Length; i++)
        {
            var value = reader.GetFieldValue<DateTimeOffset>(i);
            Assert.Equal(offsets[i], value.Offset);
            Assert.Equal(new DateTime(2024, 1, 15, 10, 30, 0), value.DateTime);
        }
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario Outline: should select edge date timestamp_tz <values>
    [SnowflakeTheory]
    [MemberData(nameof(EdgeDateTimestampTzData))]
    public async Task ShouldSelectEdgeDateTimestampTzValuesAsync(string values, string queryValues, DateTimeOffset expected)
    {
        _ = values; // used for test display name only
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT <query_values>" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {queryValues}";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain timestamps <expected_values>
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
        Assert.Equal(expected, value);

        // And Values should have timezone info
        Assert.Equal(expected.Offset, value.Offset);
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    public static IEnumerable<object[]> EdgeDateTimestampTzData()
    {
        yield return ["year 9999", "'9999-12-31 23:59:59 +00:00'::TIMESTAMP_TZ", At(9999, 12, 31, 23, 59, 59, 0)];
        yield return ["year 1900", "'1900-01-01 00:00:00 +00:00'::TIMESTAMP_TZ", At(1900, 1, 1, 0, 0, 0, 0)];
        yield return ["pre-epoch", "'1960-06-15 12:00:00 +05:00'::TIMESTAMP_TZ", At(1960, 6, 15, 12, 0, 0, 5)];
    }

    // Scenario: should handle NULL values for timestamp_tz
    [SnowflakeFact]
    public async Task ShouldHandleNullValuesForTimestampTzAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT '2024-01-15 10:30:00 +05:00'::TIMESTAMP_TZ, NULL::TIMESTAMP_TZ" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT '2024-01-15 10:30:00 +05:00'::TIMESTAMP_TZ, NULL::TIMESTAMP_TZ";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [2024-01-15 10:30:00 +05:00, NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(At(2024, 1, 15, 10, 30, 0, 5), reader.GetFieldValue<DateTimeOffset>(0));
        Assert.True(reader.IsDBNull(1), "Expected NULL for column 1");
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should download large result set with multiple chunks for timestamp_tz
    [SnowflakeFact]
    public async Task ShouldDownloadLargeResultSetWithMultipleChunksForTimestampTzAsync()
    {
        const int rowCount = 50000;
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT DATEADD(second, ROW_NUMBER() OVER (ORDER BY seq8()) - 1, '2024-01-01 00:00:00 +00:00'::TIMESTAMP_TZ) as ts FROM TABLE(GENERATOR(ROWCOUNT => 50000)) ORDER BY ts" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT DATEADD(second, ROW_NUMBER() OVER (ORDER BY seq8()) - 1, '2024-01-01 00:00:00 +00:00'::TIMESTAMP_TZ) as ts FROM TABLE(GENERATOR(ROWCOUNT => 50000)) ORDER BY ts";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain 50000 sequentially increasing timestamps from 2024-01-01 00:00:00 +00:00
        await AssertSequentialTimestampsAsync(reader, rowCount, ct).ConfigureAwait(false);
    }

    // Scenario Outline: should select <values> from table for timestamp_tz
    [SnowflakeTheory]
    [MemberData(nameof(TableTimestampTzData))]
    public async Task ShouldSelectValuesFromTableForTimestampTzAsync(string values, string insertValues, DateTimeOffset?[] expectedValues)
    {
        _ = values; // used for test display name only
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with TIMESTAMP_TZ column exists with values <insert_values>
        var tableName = $"UD_TSTZ_TBL_{Guid.NewGuid():N}".Substring(0, 30);
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (col TIMESTAMP_TZ)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        using var insertCmd = connection.CreateCommand();
        insertCmd.CommandText = $"INSERT INTO {tableName} (col) VALUES {insertValues}";
        await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT * FROM <table> ORDER BY col NULLS LAST" is executed
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT * FROM {tableName} ORDER BY col NULLS LAST";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain timestamps <expected_values>
        var rowIndex = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            if (expectedValues[rowIndex] is not { } expected)
            {
                Assert.True(reader.IsDBNull(0), $"Expected NULL at row {rowIndex}");
            }
            else
            {
                var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));
                Assert.Equal(expected, value);

                // And Values should have timezone info
                Assert.Equal(expected.Offset, value.Offset);
            }
            rowIndex++;
        }
        Assert.Equal(expectedValues.Length, rowIndex);
    }

    public static IEnumerable<object[]> TableTimestampTzData()
    {
        yield return [
            "basic",
            "('2024-01-15 10:30:00 +05:00'), ('2024-06-20 14:45:30 -08:00')",
            new DateTimeOffset?[] { At(2024, 1, 15, 10, 30, 0, 5), At(2024, 6, 20, 14, 45, 30, -8) }
        ];
        yield return [
            "epoch",
            "('1970-01-01 00:00:00 +00:00'), ('2024-01-15 10:30:00 +05:00')",
            new DateTimeOffset?[] { At(1970, 1, 1, 0, 0, 0, 0), At(2024, 1, 15, 10, 30, 0, 5) }
        ];
        yield return [
            "microseconds",
            "('2024-01-15 10:30:00 +05:00'), ('2024-01-15 10:30:00.123456 +05:00')",
            new DateTimeOffset?[] { At(2024, 1, 15, 10, 30, 0, 5), At(2024, 1, 15, 10, 30, 0, 5).AddTicks(1_234_560) }
        ];
        yield return [
            "null",
            "(NULL), ('2024-01-15 10:30:00 +05:00')",
            new DateTimeOffset?[] { At(2024, 1, 15, 10, 30, 0, 5), null }
        ];
    }

    // Scenario: should download large result set with multiple chunks from table for timestamp_tz
    [SnowflakeFact]
    public async Task ShouldDownloadLargeResultSetWithMultipleChunksFromTableForTimestampTzAsync()
    {
        const int rowCount = 50000;
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with TIMESTAMP_TZ column exists with 50000 sequential timestamp values
        var tableName = $"UD_TSTZ_LRG_{Guid.NewGuid():N}".Substring(0, 30);
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (col TIMESTAMP_TZ)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        using var insertCmd = connection.CreateCommand();
        insertCmd.CommandText = $"INSERT INTO {tableName} SELECT DATEADD(second, ROW_NUMBER() OVER (ORDER BY seq8()) - 1, '2024-01-01 00:00:00 +00:00'::TIMESTAMP_TZ) FROM TABLE(GENERATOR(ROWCOUNT => {rowCount}))";
        await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT * FROM <table> ORDER BY col NULLS LAST" is executed
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT * FROM {tableName} ORDER BY col NULLS LAST";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain 50000 sequentially increasing timestamps from 2024-01-01 00:00:00 +00:00
        await AssertSequentialTimestampsAsync(reader, rowCount, ct).ConfigureAwait(false);
    }

    // Scenario: should select timestamp_tz using parameter binding
    [SnowflakeFact]
    public async Task ShouldSelectTimestampTzUsingParameterBindingAsync()
    {
        DateTimeOffset[] bound = [At(2024, 1, 15, 10, 30, 0, 5), At(2024, 6, 20, 14, 45, 30, -8)];
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT ?::TIMESTAMP_TZ, ?::TIMESTAMP_TZ" is executed with bound timestamp values
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?::TIMESTAMP_TZ, ?::TIMESTAMP_TZ";
        for (var i = 0; i < bound.Length; i++)
        {
            var param = cmd.CreateParameter();
            param.ParameterName = (i + 1).ToString(CultureInfo.InvariantCulture);
            param.DbType = DbType.DateTimeOffset;
            param.Value = bound[i];
            cmd.Parameters.Add(param);
        }
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain the bound timestamps
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        for (var i = 0; i < bound.Length; i++)
        {
            var value = Assert.IsType<DateTimeOffset>(reader.GetValue(i));
            Assert.Equal(bound[i], value);

            // And Values should have timezone info
            Assert.Equal(bound[i].Offset, value.Offset);
        }
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should select null timestamp_tz using parameter binding
    [SnowflakeFact]
    public async Task ShouldSelectNullTimestampTzUsingParameterBindingAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT ?::TIMESTAMP_TZ" is executed with bound NULL value
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT ?::TIMESTAMP_TZ";
        var param = cmd.CreateParameter();
        param.ParameterName = "1";
        param.DbType = DbType.DateTimeOffset;
        param.Value = DBNull.Value;
        cmd.Parameters.Add(param);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.True(reader.IsDBNull(0), "Expected NULL for column 0");
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should insert timestamp_tz using parameter binding
    [SnowflakeFact]
    public async Task ShouldInsertTimestampTzUsingParameterBindingAsync()
    {
        DateTimeOffset[] testValues =
        [
            At(2024, 1, 15, 10, 30, 0, 5),
            At(2024, 6, 20, 14, 45, 30, -8),
            At(1970, 1, 1, 0, 0, 0, 0)
        ];
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with TIMESTAMP_TZ column exists
        var tableName = $"UD_TSTZ_INS_{Guid.NewGuid():N}".Substring(0, 30);
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (col TIMESTAMP_TZ)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Timestamp values are bulk-inserted using multirow binding
        using var insertCmd = connection.CreateCommand();
        insertCmd.CommandText = $"INSERT INTO {tableName} (col) VALUES (?)";
        var param = insertCmd.CreateParameter();
        param.ParameterName = "1";
        param.DbType = DbType.DateTimeOffset;
        param.Value = testValues;
        insertCmd.Parameters.Add(param);
        Assert.Equal(testValues.Length, await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

        // And Query "SELECT * FROM <table> ORDER BY col NULLS LAST" is executed
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT col FROM {tableName} ORDER BY col NULLS LAST";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then SELECT should return the same values in any order
        var selected = new List<DateTimeOffset>();
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
            selected.Add(reader.GetFieldValue<DateTimeOffset>(0));
        Assert.Equal(
            testValues.Select(Describe).OrderBy(text => text, StringComparer.Ordinal),
            selected.Select(Describe).OrderBy(text => text, StringComparer.Ordinal));
    }

    private static DateTimeOffset At(int year, int month, int day, int hour, int minute, int second, int offsetHours) =>
        new(year, month, day, hour, minute, second, TimeSpan.FromHours(offsetHours));

    private static string Describe(DateTimeOffset value) => value.ToString("O", CultureInfo.InvariantCulture);

    private static async Task AssertSequentialTimestampsAsync(DbDataReader reader, int rowCount, CancellationToken cancellationToken)
    {
        var start = At(2024, 1, 1, 0, 0, 0, 0);
        var count = 0;
        while (await reader.ReadAsync(cancellationToken).ConfigureAwait(false))
        {
            var value = reader.GetFieldValue<DateTimeOffset>(0);
            Assert.Equal(start.AddSeconds(count), value);
            Assert.Equal(TimeSpan.Zero, value.Offset);
            count++;
        }
        Assert.Equal(rowCount, count);
    }
}
