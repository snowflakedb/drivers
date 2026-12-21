extern alias OldDriver;
using System.Data;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// A GEOGRAPHY column arrives as the type of its output format: GeoJSON as a semi-structured OBJECT, WKT and EWKT as
/// TEXT, WKB and EWKB as BINARY. Every getter behaves as it does for that type.
/// </summary>
public abstract class GeographyGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int LargeRowCount = 200000;

    private const string PointSql = "TO_GEOGRAPHY('POINT(-122.35 37.55)')";
    private const string LineStringSql = "TO_GEOGRAPHY('LINESTRING(0 0, 1 1, 2 2)')";
    private const string PolygonSql = "TO_GEOGRAPHY('POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))')";
    private const string GeoJsonInputSql = "TO_GEOGRAPHY('{\"type\":\"Point\",\"coordinates\":[-122.35,37.55]}')";
    private const string OriginSql = "TO_GEOGRAPHY('POINT(0 0)')";
    private const string NullSql = "NULL::GEOGRAPHY";

    private const string GeoJsonPoint = "{\n  \"coordinates\": [\n    -122.35,\n    37.55\n  ],\n  \"type\": \"Point\"\n}";
    private const string GeoJsonLineString =
        "{\n  \"coordinates\": [\n    [\n      0,\n      0\n    ],\n    [\n      1,\n      1\n    ],\n    [\n      2,\n      2\n    ]\n  ],\n  \"type\": \"LineString\"\n}";
    private const string GeoJsonPolygon =
        "{\n  \"coordinates\": [\n    [\n      [\n        0,\n        0\n      ],\n      [\n        10,\n        0\n      ],\n      [\n        10,\n        10\n      ],\n"
        + "      [\n        0,\n        10\n      ],\n      [\n        0,\n        0\n      ]\n    ]\n  ],\n  \"type\": \"Polygon\"\n}";
    private const string WktPoint = "POINT(-122.35 37.55)";
    private const string WktLineString = "LINESTRING(0 0,1 1,2 2)";
    private const string WktPolygon = "POLYGON((0 0,10 0,10 10,0 10,0 0))";
    private const string Srid = "SRID=4326;";

    private const string WkbPoint = "01010000006666666666965EC06666666666C64240";
    private const string WkbLineString =
        "01020000000300000000000000000000000000000000000000000000000000F03F000000000000F03F00000000000000400000000000000040";
    private const string WkbPolygon =
        "0103000000010000000500000000000000000000000000000000000000000000000000244000000000000000000000000000002440000000"
        + "00000024400000000000000000000000000000244000000000000000000000000000000000";
    private const string WkbOrigin = "010100000000000000000000000000000000000000";
    private const string EwkbPoint = "0101000020E61000006666666666965EC06666666666C64240";
    private const string EwkbLineString =
        "0102000020E61000000300000000000000000000000000000000000000000000000000F03F000000000000F03F0000000000000040000000"
        + "0000000040";
    private const string EwkbPolygon =
        "0103000020E6100000010000000500000000000000000000000000000000000000000000000000244000000000000000000000000000002440"
        + "00000000000024400000000000000000000000000000244000000000000000000000000000000000";
    private const string EwkbOrigin = "0101000020E610000000000000000000000000000000000000";

    private static readonly string[] TextFormats = ["GeoJSON", "WKT", "EWKT"];
    private static readonly string[] BinaryFormats = ["WKB", "EWKB"];

    private static readonly (string Format, string Sql, string Value)[] TextRows =
    [
        ("GeoJSON", PointSql, GeoJsonPoint),
        ("GeoJSON", LineStringSql, GeoJsonLineString),
        ("GeoJSON", PolygonSql, GeoJsonPolygon),
        ("GeoJSON", GeoJsonInputSql, GeoJsonPoint),
        ("WKT", PointSql, WktPoint),
        ("WKT", LineStringSql, WktLineString),
        ("WKT", PolygonSql, WktPolygon),
        ("WKT", GeoJsonInputSql, WktPoint),
        ("EWKT", PointSql, Srid + WktPoint),
        ("EWKT", LineStringSql, Srid + WktLineString),
        ("EWKT", PolygonSql, Srid + WktPolygon),
        ("EWKT", GeoJsonInputSql, Srid + WktPoint),
    ];

    private static readonly (string Format, string Sql, string Value)[] BinaryRows =
    [
        ("WKB", PointSql, WkbPoint),
        ("WKB", LineStringSql, WkbLineString),
        ("WKB", PolygonSql, WkbPolygon),
        ("WKB", GeoJsonInputSql, WkbPoint),
        ("WKB", OriginSql, WkbOrigin),
        ("EWKB", PointSql, EwkbPoint),
        ("EWKB", LineStringSql, EwkbLineString),
        ("EWKB", PolygonSql, EwkbPolygon),
        ("EWKB", GeoJsonInputSql, EwkbPoint),
        ("EWKB", OriginSql, EwkbOrigin),
    ];

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected GeographyGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    public static TheoryData<string, string, string> TextValues => Values(TextRows);

    public static TheoryData<string, string, string> BinaryValues => Values(BinaryRows);

    public static TheoryData<string, string> TextExpressions => Expressions(TextRows);

    public static TheoryData<string, string> BinaryExpressions => Expressions(BinaryRows);

    public static TheoryData<string> Formats => new(TextFormats.Concat(BinaryFormats));

    private static bool OldCharApplies =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-char-one-unit");

    private static bool OldJsonBooleanApplies =>
        ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"));

    [SnowflakeTheory]
    [InlineData("GeoJSON", "OBJECT", typeof(string), SFDataType.OBJECT, 16777216)]
    [InlineData("WKT", "TEXT", typeof(string), SFDataType.TEXT, 134217728)]
    [InlineData("EWKT", "TEXT", typeof(string), SFDataType.TEXT, 134217728)]
    [InlineData("WKB", "BINARY", typeof(byte[]), SFDataType.BINARY, 67108864)]
    [InlineData("EWKB", "BINARY", typeof(byte[]), SFDataType.BINARY, 67108864)]
    public async Task MetadataIsTheWireTypeOfTheOutputFormatAsync(string format, string typeName, Type fieldType, SFDataType providerType, int columnSize)
    {
        // Given a GEOGRAPHY column named G and a session GEOGRAPHY_OUTPUT_FORMAT
        // When its metadata is read
        await OnRowAsync(format, PointSql + " AS G", reader =>
        {
            // Then the field type, the type name and the schema table are those of the format's wire type
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("G", reader.GetName(0));
            Assert.Equal(fieldType, reader.GetFieldType(0));
            Assert.Equal(typeName, reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("G", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(columnSize, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(fieldType, column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            Assert.Equal(providerType.ToString(), ((SFDataType)Assert.IsType<int>(column[SchemaTableColumn.ProviderType])).ToString());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextValues))]
    public async Task TextFormatsReadTheServerTextAsync(string format, string sql, string expected)
    {
        // Given a GEOGRAPHY value in the GeoJSON, WKT or EWKT output format
        // When the value, string, character and byte getters read it
        await OnRowAsync(format, sql + " AS G", reader =>
        {
            // Then each returns the server's text, and the bytes are its UTF-8
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<string>(reader[0]));
            Assert.Equal(expected, Assert.IsType<string>(reader["G"]));
            Assert.Equal(expected, reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(expected, text.ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
            GetterMatrix.AssertChars(reader, 0, expected);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryValues))]
    public async Task BinaryFormatsReadTheServerBytesAsync(string format, string sql, string hex)
    {
        var expected = FromHex(hex);

        // Given a GEOGRAPHY value in the WKB or EWKB output format
        // When the value, byte, string and character getters read it
        await OnRowAsync(format, sql + " AS G", reader =>
        {
            // Then the value is the server's bytes, and the text and characters follow the BINARY conversions
            Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader[0]));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader["G"]));
            Assert.Equal(expected, reader.GetFieldValue<byte[]>(0));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader.GetFieldValue<object>(0)));
            GetterMatrix.AssertBytes(reader, 0, expected);
            GetterMatrix.AssertBinaryText(reader, hex);
            GetterMatrix.AssertBinaryChars(reader, hex, Encoding.UTF8.GetString(expected), ByteChars(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Formats))]
    public async Task GetFieldValueOfAnotherTypeThrowsInvalidCastAsync(string format)
    {
        // Given a GEOGRAPHY value in any output format
        // When GetFieldValue reads it as a type other than its field type or object
        await OnRowAsync(format, PointSql, reader =>
        {
            // Then both drivers throw InvalidCastException, because GetFieldValue casts GetValue
            if (BinaryFormats.Contains(format))
                Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            else
                Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<decimal>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextValues))]
    public async Task TextFormatsGetCharIsTheFirstCharacterOnlyWithOldValuesAsync(string format, string sql, string text)
    {
        // Given a GEOGRAPHY value in the GeoJSON, WKT or EWKT output format
        // When GetChar reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values return the first character on both result formats, and the new driver's default throws 270003
            if (OldCharApplies)
                Assert.Equal(text[0], reader.GetChar(0));
            else
                GetterMatrix.AssertSnowflakeError(() => reader.GetChar(0), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextExpressions))]
    public async Task TextFormatsGetBooleanIsFalseOnlyForOldJsonAsync(string format, string sql)
    {
        // Given a GEOGRAPHY value in the GeoJSON, WKT or EWKT output format
        // When GetBoolean reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values on a JSON result return false because the first character is not 1, t or T; the old driver's
            // Arrow result throws InvalidCastException; the new driver otherwise throws 270003
            if (OldJsonBooleanApplies)
                Assert.False(reader.GetBoolean(0));
            else
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextExpressions))]
    public async Task TextFormatsTypedGettersFailAsync(string format, string sql)
    {
        // Given a GEOGRAPHY value in the GeoJSON, WKT or EWKT output format
        // When a numeric, Guid, DateTime or TimeSpan getter reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception its parser raised
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryValues))]
    public async Task BinaryFormatsCharAndBooleanReadTheFirstHexCharacterOnlyForOldJsonAsync(string format, string sql, string hex)
    {
        // Given a GEOGRAPHY value in the WKB or EWKB output format
        // When GetChar and GetBoolean read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values on a JSON result read the first hex character, '0', so GetBoolean is false; the old driver's
            // Arrow result throws InvalidCastException; the new driver otherwise throws 270003
            GetterMatrix.AssertHexNumber(() => reader.GetChar(0), () => Assert.Equal(hex[0], reader.GetChar(0)));
            GetterMatrix.AssertHexNumber(() => reader.GetBoolean(0), () => Assert.False(reader.GetBoolean(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryExpressions))]
    public async Task BinaryFormatsIntegerGettersFailAsync(string format, string sql)
    {
        var oldJson = format == "WKB" ? typeof(OverflowException) : typeof(FormatException);

        // Given a GEOGRAPHY value in the WKB or EWKB output format
        // When an integer getter reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the old driver's JSON result overflows on WKB, whose hex text starts with more digits than fit, and fails
            // to parse EWKB, whose hex text has a letter after ten digits; the old driver's Arrow result throws
            // InvalidCastException; the new driver throws 270003
            GetterMatrix.AssertFails(() => reader.GetByte(0), oldJson, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), oldJson, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), oldJson, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), oldJson, typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData("WKB", PointSql, typeof(FormatException), null)]
    [InlineData("WKB", LineStringSql, typeof(FormatException), null)]
    [InlineData("WKB", PolygonSql, typeof(OverflowException), "1.0300000001E+184")]
    [InlineData("WKB", OriginSql, typeof(OverflowException), "1.01E+40")]
    [InlineData("EWKB", PointSql, typeof(FormatException), null)]
    [InlineData("EWKB", LineStringSql, typeof(FormatException), null)]
    [InlineData("EWKB", PolygonSql, typeof(FormatException), "Infinity")]
    [InlineData("EWKB", OriginSql, typeof(FormatException), "Infinity")]
    public async Task BinaryFormatsFractionalGettersParseTheHexTextOnlyForOldJsonAsync(string format, string sql, Type oldJsonDecimal, string? oldJsonDouble)
    {
        // Given a GEOGRAPHY value in the WKB or EWKB output format
        // When GetDecimal, GetDouble and GetFloat read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the old driver's JSON result parses the hex text as a number: all-digit WKB is a large finite number,
            // EWKB whose text is digits around the E of its SRID is an exponent past the double range, and any other text
            // fails; the old driver's Arrow result throws InvalidCastException; the new driver's default throws 270003
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), oldJsonDecimal, typeof(InvalidCastException));
            if (oldJsonDouble is null)
            {
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(InvalidCastException));
            }
            else
            {
                var value = double.Parse(oldJsonDouble, CultureInfo.InvariantCulture);
                AssertHexFraction(() => reader.GetDouble(0), value, double.IsInfinity(value));
                AssertHexFraction(() => reader.GetFloat(0), (float)value, float.IsInfinity((float)value));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryExpressions))]
    public async Task BinaryFormatsGuidDateTimeAndTimeSpanGettersFailAsync(string format, string sql)
    {
        // Given a GEOGRAPHY value in the WKB or EWKB output format
        // When GetGuid, GetDateTime and GetTimeSpan read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception of each result format
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(InvalidCastException));
            GetterMatrix.AssertSnowflakeError(() => GetterMatrix.ReadTimeSpan(reader), InvalidDataConversion);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Formats))]
    public async Task StructuredGettersFailAsync(string format)
    {
        // Given a GEOGRAPHY value and a NULL GEOGRAPHY in any output format
        // When GetArray, GetMap and GetObject read them
        await OnRowAsync(format, PointSql + ", " + NullSql, reader =>
        {
            // Then both drivers throw 270062, because the column has no structured field metadata
            for (var ordinal = 0; ordinal < reader.FieldCount; ordinal++)
            {
                var column = ordinal;
                GetterMatrix.AssertStructuredReadFails(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetArray<int>(column), newReader => newReader.GetArray<int>(column)),
                    "when getting an array",
                    "Method GetArray<System.Int32> can be used only for structured array or vector types");
                GetterMatrix.AssertStructuredReadFails(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetMap<string, int>(column), newReader => newReader.GetMap<string, int>(column)),
                    "when getting a map",
                    "Method GetMap<System.String, System.Int32> can be used only for structured map");
                GetterMatrix.AssertStructuredReadFails(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetObject<object>(column), newReader => newReader.GetObject<object>(column)),
                    "when getting an object",
                    "Method GetObject<System.Object> can be used only for structured object");
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Formats))]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync(string format)
    {
        // Given a NULL GEOGRAPHY in any output format
        // When every getter reads it
        await OnRowAsync(format, NullSql + " AS G", reader =>
        {
            // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty, and
            // every typed and copy getter fails or copies nothing as the format's wire type defines
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["G"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));

            if (BinaryFormats.Contains(format))
                AssertBinaryNullCopiesFail(reader);
            else
                GetterMatrix.AssertTextNullCopies(reader);

            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(NullReferenceException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Formats))]
    public async Task TableColumnReadsAsTheLiteralsDoAsync(string format)
    {
        var ct = TestContext.Current.CancellationToken;
        var expected = TableValues(format);
        var tableName = $"UD_GEOGRAPHY_MATRIX_{Guid.NewGuid():N}";
        using var connection = await OpenAsync(format, ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            // Given a temporary table with a point, a line string, a polygon and a NULL GEOGRAPHY
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, G GEOGRAPHY)";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} (I, G) SELECT 1, {PointSql} UNION ALL SELECT 2, {LineStringSql} "
                + $"UNION ALL SELECT 3, {PolygonSql} UNION ALL SELECT 4, NULL";
            Assert.Equal(4, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            // When the rows are read in each output format with the async and sync getters and loaded into a DataTable
            command.CommandText = $"SELECT I, G FROM {tableName} ORDER BY I";
            using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
            {
                // Then each row reads as its literal does, and the DataTable column has the format's field type
                foreach (var value in expected)
                {
                    Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                    Assert.False(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                    Assert.Equal(value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));
                    Assert.Equal(value, reader.GetValue(1));
                }

                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                Assert.True(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                Assert.Same(DBNull.Value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));
                Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
            }

            using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
            {
                var table = new DataTable();
                table.Load(reader);
                Assert.Equal(expected[0].GetType(), Assert.IsType<DataColumn>(table.Columns["G"]).DataType);
                Assert.Equal(
                    expected.Append(DBNull.Value).ToArray(),
                    table.Rows.Cast<DataRow>().Select(static row => row["G"]).ToArray());
            }
        }
        finally
        {
            command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    [SnowflakeFact]
    public async Task EveryRowOfAMultiChunkWkbResultReadsItsBytesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync("WKB", ct).ConfigureAwait(false);

        // Given 200,000 rows whose WKB GEOGRAPHY is a point built from the row id, away from the poles and the
        // antimeridian
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT id, ST_MAKEPOINT(id % 359 - 179, id % 171 - 85) AS G "
            + $"FROM (SELECT seq8() AS id FROM TABLE(GENERATOR(ROWCOUNT => {LargeRowCount}))) ORDER BY id";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When every row is read
        var rows = 0L;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            // Then every chunk reads the exact bytes of its row
            Assert.Equal(rows, reader.GetInt64(0));
            Assert.Equal(WkbPointBytes(rows % 359 - 179, rows % 171 - 85), reader.GetFieldValue<byte[]>(1));
            rows++;
        }

        Assert.Equal(LargeRowCount, rows);
    }

    [SnowflakeFact]
    public async Task GermanCultureLeavesTheTextAndTheHexNumberUnchangedAsync()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            // Given a German current culture, a WKT point with fractional coordinates and an all-digit WKB point
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");

            // When the string and fractional getters read them
            await OnRowAsync("WKT", PointSql, reader =>
            {
                // Then the WKT text keeps its decimal points and its numeric reads still fail, and old values on a JSON result
                // parse the WKB hex text to the same number as under the invariant culture
                Assert.Equal(WktPoint, reader.GetString(0));
                Assert.Equal(WktPoint, Assert.IsType<string>(reader.GetValue(0)));
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
            await OnRowAsync("WKB", OriginSql, reader =>
                GetterMatrix.AssertHexNumber(() => reader.GetDouble(0), () => Assert.Equal(1.01E+40, reader.GetDouble(0))),
                TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    private static void AssertHexFraction<T>(Func<T> read, T expected, bool infinite)
    {
        if (infinite && RuntimeNumbers.ParseOverflowThrows)
            GetterMatrix.AssertFails(() => read(), typeof(OverflowException), typeof(InvalidCastException));
        else
            GetterMatrix.AssertHexNumber(() => read(), () => Assert.Equal(expected, read()));
    }

    private static void AssertBinaryNullCopiesFail(DbDataReader reader)
    {
        GetterMatrix.AssertFails(() => reader.GetBytes(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
        GetterMatrix.AssertFails(() => reader.GetChars(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
        GetterMatrix.AssertFails(() => reader.GetBytes(0, 0, new byte[1], 0, 1), typeof(InvalidCastException), typeof(InvalidCastException));
        GetterMatrix.AssertFails(() => reader.GetChars(0, 0, new char[1], 0, 1), typeof(InvalidCastException), typeof(InvalidCastException));
        GetterMatrix.AssertFails(() => reader.GetStream(0), typeof(InvalidCastException), typeof(InvalidCastException));
    }

    private static object[] TableValues(string format) => format switch
    {
        "GeoJSON" => [GeoJsonPoint, GeoJsonLineString, GeoJsonPolygon],
        "WKT" => [WktPoint, WktLineString, WktPolygon],
        "EWKT" => [Srid + WktPoint, Srid + WktLineString, Srid + WktPolygon],
        "WKB" => [FromHex(WkbPoint), FromHex(WkbLineString), FromHex(WkbPolygon)],
        "EWKB" => [FromHex(EwkbPoint), FromHex(EwkbLineString), FromHex(EwkbPolygon)],
        _ => throw new ArgumentOutOfRangeException(nameof(format), format, null),
    };

    private static byte[] WkbPointBytes(double longitude, double latitude)
    {
        var bytes = new byte[21];
        bytes[0] = 1;
        bytes[1] = 1;
        WriteLittleEndian(bytes, 5, longitude);
        WriteLittleEndian(bytes, 13, latitude);
        return bytes;
    }

    private static void WriteLittleEndian(byte[] bytes, int offset, double value)
    {
        var bits = BitConverter.DoubleToInt64Bits(value);
        for (var i = 0; i < 8; i++)
            bytes[offset + i] = (byte)(bits >> (8 * i));
    }

    private async Task OnRowAsync(string format, string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken)
    {
        using var connection = await OpenAsync(format, cancellationToken).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT " + selectList;
        using var reader = await command.ExecuteReaderAsync(cancellationToken).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        assert(reader);
    }

    private async Task<ISnowflakeDbConnection> OpenAsync(string format, CancellationToken cancellationToken)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        connection.PreventPooling();
        using var command = connection.CreateCommand();
        command.CommandText = $"ALTER SESSION SET GEOGRAPHY_OUTPUT_FORMAT = '{format}'";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static TheoryData<string, string, string> Values((string Format, string Sql, string Value)[] rows)
    {
        var data = new TheoryData<string, string, string>();
        foreach (var (format, sql, value) in rows)
            data.Add(format, sql, value);
        return data;
    }

    private static TheoryData<string, string> Expressions((string Format, string Sql, string Value)[] rows)
    {
        var data = new TheoryData<string, string>();
        foreach (var (format, sql, _) in rows)
            data.Add(format, sql);
        return data;
    }

    private static byte[] FromHex(string hex)
    {
        var bytes = new byte[hex.Length / 2];
        for (var i = 0; i < bytes.Length; i++)
            bytes[i] = byte.Parse(hex.Substring(i * 2, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture);

        return bytes;
    }

    private static string ByteChars(byte[] bytes)
    {
        var chars = new char[bytes.Length];
        for (var i = 0; i < bytes.Length; i++)
            chars[i] = (char)bytes[i];

        return new string(chars);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class GeographyGetterMatrixTest : GeographyGetterMatrixTestBase
{
    public GeographyGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class GeographyGetterMatrixOldConversionsTest : GeographyGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public GeographyGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
