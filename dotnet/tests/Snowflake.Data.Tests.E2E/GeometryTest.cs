using System.Globalization;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

public abstract class GeometryTestBase : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private static readonly byte[] PointWkb = new byte[] { 0x01, 0x01, 0x00, 0x00, 0x00, 0x14, 0xAE, 0x47, 0xE1, 0x7A, 0x70, 0x9C, 0x40, 0x14, 0xAE, 0x47, 0xE1, 0x7A, 0xD4, 0x8B, 0x40 };
    private static readonly byte[] PointEwkb = new byte[] { 0x01, 0x01, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x14, 0xAE, 0x47, 0xE1, 0x7A, 0x70, 0x9C, 0x40, 0x14, 0xAE, 0x47, 0xE1, 0x7A, 0xD4, 0x8B, 0x40 };

    protected GeometryTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario Outline: should select <shape> geometry literal
    [SnowflakeTheory]
    [InlineData("Point", "TO_GEOMETRY('POINT(1820.12 890.56)')", "[1820.12,890.56]")]
    [InlineData("LineString", "TO_GEOMETRY('LINESTRING(0 0, 1 1, 2 2)')", "[[0,0],[1,1],[2,2]]")]
    [InlineData("Polygon", "TO_GEOMETRY('POLYGON((0 0, 4 0, 4 3, 0 3, 0 0))')", "[[[0,0],[4,0],[4,3],[0,3],[0,0]]]")]
    public async Task ShouldSelectShapeGeometryLiteralAsync(string shape, string queryValue, string expectedCoordinatesJson)
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT <query_value>" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"SELECT {queryValue}";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain a GeoJSON <shape> value
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        GeoJsonAssert.Shape(reader.GetString(0), shape, expectedCoordinatesJson);
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario Outline: should cast geometry to <expected_type> for <format> output format
    [SnowflakeTheory]
    [InlineData("GeoJSON", "str")]
    [InlineData("WKT", "str")]
    [InlineData("WKB", "bytearray")]
    [InlineData("EWKB", "bytearray")]
    [InlineData("EWKT", "str")]
    public async Task ShouldCastGeometryToExpectedTypeForFormatOutputFormatAsync(string format, string expectedType)
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        // And Session parameter GEOMETRY_OUTPUT_FORMAT is set to <format>
        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = $"ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = '{format}'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TO_GEOMETRY('POINT(1820.12 890.56)')" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT TO_GEOMETRY('POINT(1820.12 890.56)')";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should be returned as <expected_type> type
        var expectedClrType = expectedType == "bytearray" ? typeof(byte[]) : typeof(string);
        Assert.Equal(expectedClrType, reader.GetFieldType(0));
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        var value = reader.GetValue(0);
        Assert.IsType(expectedClrType, value);
        switch (format)
        {
            case "GeoJSON":
                GeoJsonAssert.Shape((string)value, "Point", "[1820.12,890.56]");
                break;
            case "WKT":
                Assert.Equal("POINT(1820.12 890.56)", (string)value);
                break;
            case "EWKT":
                Assert.Equal("SRID=0;POINT(1820.12 890.56)", (string)value);
                break;
            case "WKB":
                Assert.Equal(PointWkb, (byte[])value);
                break;
            case "EWKB":
                Assert.Equal(PointEwkb, (byte[])value);
                break;
            default:
                Assert.Fail(format);
                break;
        }
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should select geometry values from table
    [SnowflakeFact]
    public async Task ShouldSelectGeometryValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // And Table with GEOMETRY column exists with WKT values
        var tableName = $"UD_GEOM_TBL_{Guid.NewGuid():N}";
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (id INT, geom GEOMETRY)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        using var insertCmd = connection.CreateCommand();
        insertCmd.CommandText = $@"INSERT INTO {tableName}
            SELECT 1, TO_GEOMETRY('POINT(1820.12 890.56)')
            UNION ALL SELECT 2, TO_GEOMETRY('LINESTRING(0 0, 1 1, 2 2)')
            UNION ALL SELECT 3, TO_GEOMETRY('POLYGON((0 0, 4 0, 4 3, 0 3, 0 0))')";
        await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT * FROM <table> ORDER BY id" is executed
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT id, geom FROM {tableName} ORDER BY id";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain the expected GeoJSON values
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected row 1");
        Assert.Equal(1, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "Point", "[1820.12,890.56]");

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected row 2");
        Assert.Equal(2, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "LineString", "[[0,0],[1,1],[2,2]]");

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected row 3");
        Assert.Equal(3, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "Polygon", "[[[0,0],[4,0],[4,3],[0,3],[0,0]]]");

        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly three rows");
    }

    // Scenario: should handle NULL geometry values from table
    [SnowflakeFact]
    public async Task ShouldHandleNullGeometryValuesFromTableAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // And Table with GEOMETRY column exists containing NULLs and values
        var tableName = $"UD_GEOM_NUL_{Guid.NewGuid():N}";
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (id INT, geom GEOMETRY)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        using var insertCmd = connection.CreateCommand();
        insertCmd.CommandText = $@"INSERT INTO {tableName}
            SELECT 1, TO_GEOMETRY('POINT(1820.12 890.56)')
            UNION ALL SELECT 2, NULL";
        await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT * FROM <table> ORDER BY id" is executed
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT id, geom FROM {tableName} ORDER BY id";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should contain [GeoJSON Point, NULL]
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected row 1");
        Assert.Equal(1, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "Point", "[1820.12,890.56]");

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected row 2");
        Assert.Equal(2, reader.GetInt32(0));
        Assert.True(reader.IsDBNull(1), "Expected NULL at row 2");
        Assert.Same(DBNull.Value, reader.GetValue(1));
        Assert.Null(reader.GetString(1));

        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly two rows");
    }

    // Scenario: should download geometry data in multiple chunks
    [SnowflakeFact]
    public async Task ShouldDownloadGeometryDataInMultipleChunksAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        const int rowCount = 20000;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query generating 20000 geometry points is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $@"SELECT id, TO_GEOMETRY('POINT(' || id || ' ' || id || ')') AS geom
            FROM (SELECT (ROW_NUMBER() OVER (ORDER BY seq8()) - 1) AS id
            FROM TABLE(GENERATOR(ROWCOUNT => {rowCount}))) ORDER BY id";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then All 20000 rows should be fetched with valid GeoJSON Point values
        var count = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            Assert.Equal(count, reader.GetInt64(0));
            var coordinate = count.ToString(CultureInfo.InvariantCulture);
            GeoJsonAssert.Shape(reader.GetString(1), "Point", $"[{coordinate},{coordinate}]");
            count++;
        }
        Assert.Equal(rowCount, count);
    }

    // Scenario Outline: should select geometry using parameter binding with <input_type> value
    [SnowflakeTheory]
    [InlineData("WKT string", "POINT(1820.12 890.56)", false)]
    [InlineData("NULL", null, true)]
    public async Task ShouldSelectGeometryUsingParameterBindingWithInputTypeValueAsync(string inputType, string? boundValue, bool expectNull)
    {
        _ = inputType;
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Query "SELECT TO_GEOMETRY(?)" is executed with bound <input_type> value
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT TO_GEOMETRY(?)";
        var param = cmd.CreateParameter();
        param.ParameterName = "1";
        param.DbType = DbType.String;
        param.Value = boundValue ?? (object)DBNull.Value;
        cmd.Parameters.Add(param);
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then Result should <expected_result>
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");
        if (expectNull)
        {
            Assert.True(reader.IsDBNull(0), "Expected NULL result");
        }
        else
        {
            GeoJsonAssert.Shape(reader.GetString(0), "Point", "[1820.12,890.56]");
        }
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
    }

    // Scenario: should insert geometry using parameter binding
    [SnowflakeFact]
    public async Task ShouldInsertGeometryUsingParameterBindingAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        string[] wktValues = ["POINT(1820.12 890.56)", "LINESTRING(0 0, 1 1, 2 2)", "POLYGON((0 0, 4 0, 4 3, 0 3, 0 0))"];

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();

        using var altCmd = connection.CreateCommand();
        altCmd.CommandText = "ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = 'GeoJSON'";
        await altCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // And Table with GEOMETRY column exists
        var tableName = $"UD_GEOM_BND_{Guid.NewGuid():N}";
        using var createCmd = connection.CreateCommand();
        createCmd.CommandText = $"CREATE TEMPORARY TABLE {tableName} (id INT, geom GEOMETRY)";
        await createCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When Geometry WKT values are inserted using parameter binding via TO_GEOMETRY(?)
        for (var i = 0; i < wktValues.Length; i++)
        {
            using var insertCmd = connection.CreateCommand();
            insertCmd.CommandText = $"INSERT INTO {tableName} SELECT {i + 1}, TO_GEOMETRY(?)";
            var param = insertCmd.CreateParameter();
            param.ParameterName = "1";
            param.DbType = DbType.String;
            param.Value = wktValues[i];
            insertCmd.Parameters.Add(param);
            Assert.Equal(1, await insertCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false));
        }

        // Then SELECT should return the inserted GeoJSON values
        using var selectCmd = connection.CreateCommand();
        selectCmd.CommandText = $"SELECT id, geom FROM {tableName} ORDER BY id";
        using var reader = await selectCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(1, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "Point", "[1820.12,890.56]");

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(2, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "LineString", "[[0,0],[1,1],[2,2]]");

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(3, reader.GetInt32(0));
        GeoJsonAssert.Shape(reader.GetString(1), "Polygon", "[[[0,0],[4,0],[4,3],[0,3],[0,0]]]");

        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly three rows");
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class GeometryTest : GeometryTestBase
{
    public GeometryTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class GeometryOldConversionsTest : GeometryTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public GeometryOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
