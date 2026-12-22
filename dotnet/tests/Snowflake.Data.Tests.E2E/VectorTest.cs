extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Client;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class VectorTestBase : IClassFixture<ITFixture>
{
    private const int MaxDimension = 4096;
    private const int LargeRowCount = 20000;
    private const string Float32MaxSql = "3.4028234663852885981170418348451692544e38";
    private const float Float32SmallestNormal = 1.1754944e-38f;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected VectorTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // The old Arrow text on .NET Framework keeps seven digits.
    private static bool OldArrowTextKeepsSevenDigits =>
        GetterMatrix.OldValuesApply(BehaviorDifference.OldDriverOnly("BD#vector-get-array-arrow-text-parse"))
        && !ResultFormatLane.IsJson
        && !RuntimeNumbers.SingleTextIsShortest;

    // Scenario: should cast vector values to appropriate type
    [SnowflakeFact]
    public async Task ShouldCastVectorValuesToAppropriateTypeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT [1, 2, 3]::VECTOR(INT, 3), [1.5, 2.5, 3.5]::VECTOR(FLOAT, 3)" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT [1, 2, 3]::VECTOR(INT, 3), [1.5, 2.5, 3.5]::VECTOR(FLOAT, 3)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All values should be returned as appropriate type
        Assert.Equal(typeof(string), reader.GetFieldType(0));
        Assert.Equal(typeof(string), reader.GetFieldType(1));
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal("[1,2,3]", Assert.IsType<string>(reader.GetValue(0)));
        Assert.Equal("[1.500000,2.500000,3.500000]", Assert.IsType<string>(GetterMatrix.InCulture(CultureInfo.GetCultureInfo("en-US"), () => reader.GetValue(1))));
        Assert.Equal(new[] { 1, 2, 3 }, Assert.IsType<int[]>(GetterMatrix.ReadArray<int>(reader, 0)));
        Assert.Equal(new[] { 1.5f, 2.5f, 3.5f }, Assert.IsType<float[]>(GetterMatrix.ReadArray<float>(reader, 1)));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario Outline: should select <subtype> vector literal
    [SnowflakeTheory]
    [InlineData("INT-3d", "INT", "[1, 3, -5]")]
    [InlineData("INT-2d", "INT", "[40, 1234567]")]
    [InlineData("FLOAT-5d", "FLOAT", "[1.8, -3.4, 6.7, 0.0, 2.3]")]
    public async Task ShouldSelectSubtypeVectorLiteralAsync(string subtype, string vecType, string expectedValue)
    {
        _ = subtype;
        var elements = Elements(expectedValue);
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT <expected_value>::VECTOR(<vec_type>, ...)" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {expectedValue}::VECTOR({vecType}, {elements.Length})";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain <subtype> vector <expected_value>
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        if (vecType == "INT")
            Assert.Equal(elements.Select(static e => int.Parse(e, CultureInfo.InvariantCulture)).ToArray(), GetterMatrix.ReadArray<int>(reader, 0));
        else
            Assert.Equal(elements.Select(static e => float.Parse(e, CultureInfo.InvariantCulture)).ToArray(), GetterMatrix.ReadArray<float>(reader, 0));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should handle NULL vector values from literals
    [SnowflakeFact]
    public async Task ShouldHandleNullVectorValuesFromLiteralsAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT [1, 2, 3]::VECTOR(INT, 3), NULL::VECTOR(INT, 3), NULL::VECTOR(FLOAT, 3)" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT [1, 2, 3]::VECTOR(INT, 3), NULL::VECTOR(INT, 3), NULL::VECTOR(FLOAT, 3)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [[1, 2, 3], NULL, NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new[] { 1, 2, 3 }, GetterMatrix.ReadArray<int>(reader, 0));
        AssertNull(reader, 1);
        AssertNull(reader, 2);
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario Outline: should select <subtype> vector boundary values
    [SnowflakeTheory]
    [InlineData("INT", "INT", "[-2147483648, 2147483647, 0]")]
    [InlineData("FLOAT", "FLOAT", "[" + Float32MaxSql + ", -" + Float32MaxSql + ", 0.0]")]
    public async Task ShouldSelectSubtypeVectorBoundaryValuesAsync(string subtype, string vecType, string expectedValue)
    {
        _ = subtype;
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT <expected_value>::VECTOR(<vec_type>, ...)" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {expectedValue}::VECTOR({vecType}, 3)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should preserve <subtype> boundary values
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        if (vecType == "INT")
            Assert.Equal(new[] { int.MinValue, int.MaxValue, 0 }, GetterMatrix.ReadArray<int>(reader, 0));
        else
            Assert.Equal(new[] { Float32Max(), -Float32Max(), 0f }, GetterMatrix.ReadArray<float>(reader, 0));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should preserve FLOAT smallest-normal
    [SnowflakeFact]
    public async Task ShouldPreserveFloatSmallestNormalAsync()
    {
        Skip.When(ResultFormatLane.IsJson, "A JSON result carries a VECTOR(FLOAT) element as six decimals; VectorGetterMatrixTest pins that lane.");

        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query selects a VECTOR(FLOAT, ...) containing FLOAT32_SMALLEST_NORMAL
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT [1.1754944e-38]::VECTOR(FLOAT, 1)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the smallest-normal value must not underflow to zero
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        Assert.Equal(new[] { SmallestNormal() }, GetterMatrix.ReadArray<float>(reader, 0));
    }

    // Scenario: should select max-dimension vector
    [SnowflakeFact]
    public async Task ShouldSelectMaxDimensionVectorAsync()
    {
        var expected = Enumerable.Range(0, MaxDimension).Select(static i => (float)i).ToArray();
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query selecting 4096-element float vector is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT [{string.Join(", ", Enumerable.Range(0, MaxDimension))}]::VECTOR(FLOAT, {MaxDimension})";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should be a valid 4096-element float vector
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        if (BehaviorDifference.OldDriverOnly("BD#vector-get-array-arrow-text-parse") && !ResultFormatLane.IsJson)
        {
            var error = Assert.Throws<OldSnowflakeDbException>(() => GetterMatrix.ReadArray<float>(reader, 0));
            Assert.Equal(270061, error.ErrorCode);
        }
        else
        {
            Assert.Equal(expected, GetterMatrix.ReadArray<float>(reader, 0));
        }
    }

    // Scenario: should select vector values from table
    [SnowflakeFact]
    public async Task ShouldSelectVectorValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with VECTOR(INT, 3) and VECTOR(FLOAT, 5) columns exists with values
        var tableName = $"UD_VECTOR_TBL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (id INT, int_vec VECTOR(INT, 3), float_vec VECTOR(FLOAT, 5))", ct).ConfigureAwait(false);
            await ExecuteAsync(
                connection,
                $"INSERT INTO {tableName} SELECT 1, [1, 2, 3]::VECTOR(INT, 3), [1.1, 2.2, 3.3, 4.4, 5.5]::VECTOR(FLOAT, 5) "
                + "UNION ALL SELECT 2, [10, 20, 30]::VECTOR(INT, 3), [10.5, 20.5, 30.5, 40.5, 50.5]::VECTOR(FLOAT, 5)",
                ct).ConfigureAwait(false);

            // When Query "SELECT * FROM <table> ORDER BY id" is executed
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT * FROM {tableName} ORDER BY id";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then Result should contain the expected integer and float vector values
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected two rows");
            Assert.Equal(new[] { 1, 2, 3 }, GetterMatrix.ReadArray<int>(reader, 1));
            Assert.Equal(new[] { 1.1f, 2.2f, 3.3f, 4.4f, 5.5f }, GetterMatrix.ReadArray<float>(reader, 2));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected two rows");
            Assert.Equal(new[] { 10, 20, 30 }, GetterMatrix.ReadArray<int>(reader, 1));
            Assert.Equal(new[] { 10.5f, 20.5f, 30.5f, 40.5f, 50.5f }, GetterMatrix.ReadArray<float>(reader, 2));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly two rows");
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should handle NULL vector values from table
    [SnowflakeFact]
    public async Task ShouldHandleNullVectorValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // And Table with VECTOR columns exist containing NULLs and values
        var tableName = $"UD_VECTOR_NULL_{Guid.NewGuid():N}";
        try
        {
            await ExecuteAsync(connection, $"CREATE TEMPORARY TABLE {tableName} (id INT, int_vec VECTOR(INT, 3), float_vec VECTOR(FLOAT, 3))", ct).ConfigureAwait(false);
            await ExecuteAsync(
                connection,
                $"INSERT INTO {tableName} SELECT 1, [1, 2, 3]::VECTOR(INT, 3), NULL::VECTOR(FLOAT, 3) "
                + "UNION ALL SELECT 2, NULL::VECTOR(INT, 3), [1.5, 2.5, 3.5]::VECTOR(FLOAT, 3) "
                + "UNION ALL SELECT 3, NULL::VECTOR(INT, 3), NULL::VECTOR(FLOAT, 3)",
                ct).ConfigureAwait(false);

            // When Query "SELECT * FROM <table> ORDER BY id" is executed
            using var selectCmd = connection.CreateCommand();
            selectCmd.CommandText = $"SELECT * FROM {tableName} ORDER BY id";
            using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

            // Then Result should contain both vector values and NULLs
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected three rows");
            Assert.Equal(new[] { 1, 2, 3 }, GetterMatrix.ReadArray<int>(reader, 1));
            AssertNull(reader, 2);
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected three rows");
            AssertNull(reader, 1);
            Assert.Equal(new[] { 1.5f, 2.5f, 3.5f }, GetterMatrix.ReadArray<float>(reader, 2));
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected three rows");
            AssertNull(reader, 1);
            AssertNull(reader, 2);
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly three rows");
        }
        finally
        {
            await ExecuteAsync(connection, $"DROP TABLE IF EXISTS {tableName}", ct).ConfigureAwait(false);
        }
    }

    // Scenario: should download vector data in multiple chunks
    [SnowflakeFact]
    public async Task ShouldDownloadVectorDataInMultipleChunksAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query generating 20000 integer vectors is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT id, [id, id * 2, id * 3]::VECTOR(INT, 3) AS vec "
            + "FROM (SELECT (ROW_NUMBER() OVER (ORDER BY seq8()) - 1) AS id "
            + $"FROM TABLE(GENERATOR(ROWCOUNT => {LargeRowCount}))) ORDER BY id";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All 20000 rows should be fetched with valid 3-element integer vectors
        var rows = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            Assert.Equal(rows, reader.GetInt32(0));
            Assert.Equal(new[] { rows, rows * 2, rows * 3 }, GetterMatrix.ReadArray<int>(reader, 1));
            rows++;
        }

        Assert.Equal(LargeRowCount, rows);
    }

    private static string[] Elements(string literal) =>
        literal.Trim('[', ']').Split(',').Select(static e => e.Trim()).ToArray();

    private static float Float32Max() => OldArrowTextKeepsSevenDigits ? 3.402823E+38f : float.MaxValue;

    // .NET Framework writes the exponent text of a small float in seven digits, which both drivers read an Arrow float through.
    private static float SmallestNormal() =>
        !ResultFormatLane.IsJson && !RuntimeNumbers.SingleTextIsShortest ? 1.175494E-38f : Float32SmallestNormal;

    private static void AssertNull(DbDataReader reader, int ordinal)
    {
        Assert.True(reader.IsDBNull(ordinal));
        Assert.Same(DBNull.Value, reader.GetValue(ordinal));
        Assert.Null(GetterMatrix.ReadArray<int>(reader, ordinal));
        Assert.Null(GetterMatrix.ReadArray<float>(reader, ordinal));
    }

    private static async Task ExecuteAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class VectorTest : VectorTestBase
{
    public VectorTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class VectorOldConversionsTest : VectorTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public VectorOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
