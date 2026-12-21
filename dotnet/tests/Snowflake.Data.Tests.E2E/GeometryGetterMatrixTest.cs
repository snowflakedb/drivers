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

public abstract class GeometryGetterMatrixTestBase : IClassFixture<ITFixture>
{
    public static readonly TheoryData<string, Type, string, int> Metadata = new()
    {
        { GeoJson, typeof(string), "OBJECT", 16777216 },
        { Wkt, typeof(string), "TEXT", 134217728 },
        { Ewkt, typeof(string), "TEXT", 134217728 },
        { Wkb, typeof(byte[]), "BINARY", 67108864 },
        { Ewkb, typeof(byte[]), "BINARY", 67108864 },
    };

    public static readonly TheoryData<string> Formats = new() { GeoJson, Wkt, Ewkt, Wkb, Ewkb };

    public static readonly TheoryData<string, string> TextNulls = new()
    {
        { GeoJson, "OBJECT" },
        { Wkt, "TEXT" },
        { Ewkt, "TEXT" },
    };

    public static readonly TheoryData<string> BinaryFormats = new() { Wkb, Ewkb };

    public static readonly TheoryData<string, string, Type, Type, Type, Type, Type> BinaryIntegerFailures = new()
    {
        { Wkb, PointSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(FormatException), typeof(FormatException) },
        { Wkb, SridPointSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(FormatException), typeof(FormatException) },
        { Wkb, LineStringSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(FormatException) },
        { Wkb, PolygonSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException) },
        { Ewkb, PointSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(FormatException) },
        { Ewkb, SridPointSql, typeof(FormatException), typeof(FormatException), typeof(FormatException), typeof(FormatException), typeof(FormatException) },
        { Ewkb, LineStringSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(FormatException) },
        { Ewkb, PolygonSql, typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException), typeof(OverflowException) },
    };

    public static readonly TheoryData<string, string> BinaryHexThatIsNotANumber = new()
    {
        { Wkb, PointSql },
        { Wkb, SridPointSql },
        { Wkb, LineStringSql },
        { Ewkb, PointSql },
        { Ewkb, SridPointSql },
        { Ewkb, LineStringSql },
    };

    public static readonly TheoryData<string, string, double> BinaryHexThatIsADecimalNumber = new()
    {
        { Wkb, PolygonSql, 1.0300000001E+184 },
        { Ewkb, PolygonSql, 1.0300002E+192 },
    };

    private const int LargeRowCount = 200000;

    private const string GeoJson = "GeoJSON";
    private const string Wkt = "WKT";
    private const string Ewkt = "EWKT";
    private const string Wkb = "WKB";
    private const string Ewkb = "EWKB";

    private const string PointSql = "TO_GEOMETRY('POINT(1820.12 890.56)')";
    private const string SridPointSql = "TO_GEOMETRY('SRID=4326;POINT(1820.12 890.56)')";
    private const string LineStringSql = "TO_GEOMETRY('LINESTRING(0 0, 1 1, 2 2)')";
    private const string PolygonSql = "TO_GEOMETRY('POLYGON((0 0, 4 0, 4 3, 0 3, 0 0))')";
    private const string NullSql = "NULL::GEOMETRY";

    private const string PointGeoJson = "{\n  \"coordinates\": [\n    1.820120000000000e+03,\n    8.905599999999999e+02\n  ],\n  \"type\": \"Point\"\n}";
    private const string LineStringGeoJson = "{\n  \"coordinates\": [\n    [\n      0.000000000000000e+00,\n      0.000000000000000e+00\n    ],\n    [\n      1.000000000000000e+00,\n      1.000000000000000e+00\n    ],\n    [\n      2.000000000000000e+00,\n      2.000000000000000e+00\n    ]\n  ],\n  \"type\": \"LineString\"\n}";
    private const string PolygonGeoJson = "{\n  \"coordinates\": [\n    [\n      [\n        0.000000000000000e+00,\n        0.000000000000000e+00\n      ],\n      [\n        4.000000000000000e+00,\n        0.000000000000000e+00\n      ],\n      [\n        4.000000000000000e+00,\n        3.000000000000000e+00\n      ],\n      [\n        0.000000000000000e+00,\n        3.000000000000000e+00\n      ],\n      [\n        0.000000000000000e+00,\n        0.000000000000000e+00\n      ]\n    ]\n  ],\n  \"type\": \"Polygon\"\n}";

    private const string PointWkb = "010100000014AE47E17A709C4014AE47E17AD48B40";
    private const string LineStringWkb = "01020000000300000000000000000000000000000000000000000000000000F03F000000000000F03F00000000000000400000000000000040";
    private const string PolygonWkb = "010300000001000000050000000000000000000000000000000000000000000000000010400000000000000000000000000000104000000000000008400000000000000000000000000000084000000000000000000000000000000000";
    private const string PointEwkb = "01010000200000000014AE47E17A709C4014AE47E17AD48B40";
    private const string SridPointEwkb = "0101000020E610000014AE47E17A709C4014AE47E17AD48B40";
    private const string LineStringEwkb = "0102000020000000000300000000000000000000000000000000000000000000000000F03F000000000000F03F00000000000000400000000000000040";
    private const string PolygonEwkb = "01030000200000000001000000050000000000000000000000000000000000000000000000000010400000000000000000000000000000104000000000000008400000000000000000000000000000084000000000000000000000000000000000";

    private static readonly string[] Expressions = [PointSql, SridPointSql, LineStringSql, PolygonSql];

    private static readonly (string Format, string Sql, string Text)[] TextRows =
    [
        (GeoJson, PointSql, PointGeoJson),
        (GeoJson, SridPointSql, PointGeoJson),
        (GeoJson, LineStringSql, LineStringGeoJson),
        (GeoJson, PolygonSql, PolygonGeoJson),
        (Wkt, PointSql, "POINT(1820.12 890.56)"),
        (Wkt, SridPointSql, "POINT(1820.12 890.56)"),
        (Wkt, LineStringSql, "LINESTRING(0 0,1 1,2 2)"),
        (Wkt, PolygonSql, "POLYGON((0 0,4 0,4 3,0 3,0 0))"),
        (Ewkt, PointSql, "SRID=0;POINT(1820.12 890.56)"),
        (Ewkt, SridPointSql, "SRID=4326;POINT(1820.12 890.56)"),
        (Ewkt, LineStringSql, "SRID=0;LINESTRING(0 0,1 1,2 2)"),
        (Ewkt, PolygonSql, "SRID=0;POLYGON((0 0,4 0,4 3,0 3,0 0))"),
    ];

    private static readonly (string Format, string Sql, string Hex)[] BinaryRows =
    [
        (Wkb, PointSql, PointWkb),
        (Wkb, SridPointSql, PointWkb),
        (Wkb, LineStringSql, LineStringWkb),
        (Wkb, PolygonSql, PolygonWkb),
        (Ewkb, PointSql, PointEwkb),
        (Ewkb, SridPointSql, SridPointEwkb),
        (Ewkb, LineStringSql, LineStringEwkb),
        (Ewkb, PolygonSql, PolygonEwkb),
    ];

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected GeometryGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    public static TheoryData<string, string, string> TextValues
    {
        get
        {
            var data = new TheoryData<string, string, string>();
            foreach (var (format, sql, text) in TextRows)
                data.Add(format, sql, text);
            return data;
        }
    }

    public static TheoryData<string, string> TextExpressions
    {
        get
        {
            var data = new TheoryData<string, string>();
            foreach (var (format, sql, _) in TextRows)
                data.Add(format, sql);
            return data;
        }
    }

    public static TheoryData<string, string, string> BinaryValues
    {
        get
        {
            var data = new TheoryData<string, string, string>();
            foreach (var (format, sql, hex) in BinaryRows)
                data.Add(format, sql, hex);
            return data;
        }
    }

    public static TheoryData<string, string> BinaryExpressions
    {
        get
        {
            var data = new TheoryData<string, string>();
            foreach (var (format, sql, _) in BinaryRows)
                data.Add(format, sql);
            return data;
        }
    }

    // Old values apply on the old driver, and on the new driver while the old-conversions flag is on.
    private static bool OldJsonHexTextApplies =>
        ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#binary-hex-text-not-a-number"));

    private static bool OldArrowBinaryStringApplies =>
        !ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#binary-get-string-hex"));

    private static bool OldBinaryCharsApply =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#binary-get-chars-hex");

    private static bool OldTextCharApplies =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-char-one-unit");

    private static bool OldJsonTextBooleanApplies =>
        ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#text-get-boolean-tokens"));

    [SnowflakeTheory]
    [MemberData(nameof(Metadata))]
    public async Task MetadataIsTheTypeOfTheOutputFormatAsync(string format, Type fieldType, string typeName, int columnSize)
    {
        // Given a GEOMETRY column named VAL and a GEOMETRY_OUTPUT_FORMAT
        // When its metadata is read
        await OnRowAsync(format, PointSql + " AS VAL", reader =>
        {
            // Then the column reports the type the output format is sent as: OBJECT for GeoJSON, TEXT for WKT and EWKT,
            // BINARY for WKB and EWKB
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("VAL", reader.GetName(0));
            Assert.Equal(fieldType, reader.GetFieldType(0));
            Assert.Equal(typeName, reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("VAL", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(columnSize, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(fieldType, column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            Assert.Equal(typeName, ((SFDataType)Assert.IsType<int>(column[SchemaTableColumn.ProviderType])).ToString());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextValues))]
    public async Task TextValueAndStringGettersReturnTheTextAsync(string format, string sql, string expected)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When GetValue, the indexers, GetString, GetTextReader and GetFieldValue<string|object> read it
        await OnRowAsync(format, sql + " AS VAL", reader =>
        {
            // Then each returns the server's text for that format
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<string>(reader[0]));
            Assert.Equal(expected, Assert.IsType<string>(reader["VAL"]));
            Assert.Equal(expected, reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(expected, text.ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextValues))]
    public async Task TextCopyGettersReturnTheTextAsync(string format, string sql, string expected)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When GetChars, GetBytes and GetStream copy it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the characters are the text and the bytes are its ASCII encoding on every lane
            GetterMatrix.AssertChars(reader, 0, expected);
            GetterMatrix.AssertBytes(reader, 0, Encoding.ASCII.GetBytes(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextValues))]
    public async Task TextGetCharIsTheFirstCharacterOnlyWithOldValuesAsync(string format, string sql, string expected)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When GetChar reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values return the first character on both result formats, and the new driver's default throws 270003
            if (OldTextCharApplies)
                Assert.Equal(expected[0], reader.GetChar(0));
            else
                GetterMatrix.AssertSnowflakeError(() => reader.GetChar(0), 270003);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextExpressions))]
    public async Task TextGetBooleanIsFalseOnlyForOldJsonAsync(string format, string sql)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When GetBoolean reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values on a JSON result return false because the first character is not 1, t or T; the old driver's
            // Arrow result throws InvalidCastException; the new driver otherwise throws 270003
            if (OldJsonTextBooleanApplies)
                Assert.False(reader.GetBoolean(0));
            else
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextExpressions))]
    public async Task TextTypedGettersFailAsync(string format, string sql)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When a numeric, GUID, date or time getter reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception of each result format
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
    [MemberData(nameof(TextExpressions))]
    public async Task TextGetFieldValueOfAnotherTypeThrowsInvalidCastAsync(string format, string sql)
    {
        // Given a GEOMETRY value in GeoJSON, WKT or EWKT
        // When GetFieldValue reads it as a type other than string or object
        await OnRowAsync(format, sql, reader =>
        {
            // Then both drivers throw InvalidCastException
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryValues))]
    public async Task BinaryValueAndByteGettersReturnTheRawBytesAsync(string format, string sql, string hex)
    {
        var expected = FromHex(hex);

        // Given a GEOMETRY value in WKB or EWKB
        // When GetValue, the indexers, GetFieldValue<byte[]|object>, GetBytes and GetStream read it
        await OnRowAsync(format, sql + " AS VAL", reader =>
        {
            // Then each returns the raw bytes
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader[0]));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader["VAL"]));
            Assert.Equal(expected, reader.GetFieldValue<byte[]>(0));
            Assert.Equal(expected, Assert.IsType<byte[]>(reader.GetFieldValue<object>(0)));
            GetterMatrix.AssertBytes(reader, 0, expected);
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryValues))]
    public async Task BinaryStringIsUpperHexUnlessOldArrowAsync(string format, string sql, string hex)
    {
        // Given a GEOMETRY value in WKB or EWKB
        // When GetString and GetTextReader read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the text is upper-case hex, except where old values apply to an Arrow result, which returns the array's
            // type name
            var expected = OldArrowBinaryStringApplies ? "System.Byte[]" : hex;
            Assert.Equal(expected, reader.GetString(0));
            using var text = reader.GetTextReader(0);
            Assert.Equal(expected, text.ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryValues))]
    public async Task BinaryCharsFollowTheConversionModeAsync(string format, string sql, string hex)
    {
        var bytes = FromHex(hex);

        // Given a GEOMETRY value in WKB or EWKB
        // When GetChars copies it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver's default copies upper-case hex; old values decode the bytes as UTF-8 on a JSON result and
            // widen each byte to a character on an Arrow result
            string expected;
            if (!OldBinaryCharsApply)
                expected = hex;
            else if (ResultFormatLane.IsJson)
                expected = Encoding.UTF8.GetString(bytes);
            else
                expected = ByteChars(bytes);
            GetterMatrix.AssertChars(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryExpressions))]
    public async Task BinaryCharAndBooleanReadTheHexOnlyForOldJsonAsync(string format, string sql)
    {
        // Given a GEOMETRY value in WKB or EWKB, whose hex starts with 0
        // When GetChar and GetBoolean read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values on a JSON result read the hex text ('0' and false); the old driver's Arrow result throws
            // InvalidCastException; the new driver otherwise throws 270003
            if (OldJsonHexTextApplies)
            {
                Assert.Equal('0', reader.GetChar(0));
                Assert.False(reader.GetBoolean(0));
            }
            else
            {
                GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryIntegerFailures))]
    public async Task BinaryIntegerAndDecimalGettersFailAsync(
        string format,
        string sql,
        Type oldJsonByte,
        Type oldJsonInt16,
        Type oldJsonInt32,
        Type oldJsonInt64,
        Type oldJsonDecimal)
    {
        // Given a GEOMETRY value in WKB or EWKB
        // When an integer getter or GetDecimal reads it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003; the old driver parses the hex text on a JSON result, which overflows or is
            // not a number, and throws InvalidCastException on an Arrow result
            GetterMatrix.AssertFails(() => reader.GetByte(0), oldJsonByte, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), oldJsonInt16, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), oldJsonInt32, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), oldJsonInt64, typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), oldJsonDecimal, typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryHexThatIsNotANumber))]
    public async Task BinaryDoubleAndFloatRejectHexThatIsNotANumberAsync(string format, string sql)
    {
        // Given a GEOMETRY value in WKB or EWKB whose hex contains letters
        // When GetDouble and GetFloat read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws FormatException on a JSON result and
            // InvalidCastException on an Arrow result
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryHexThatIsADecimalNumber))]
    public async Task BinaryDigitOnlyHexIsANumberOnlyForOldJsonAsync(string format, string sql, double expected)
    {
        // Given a POLYGON in WKB or EWKB, whose hex has only decimal digits
        // When GetDouble and GetFloat read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then old values on a JSON result parse the hex text as a decimal number, and GetFloat is infinity where the
            // runtime's float parse saturates and fails where it throws on overflow; the old driver's Arrow result throws
            // InvalidCastException; the new driver otherwise throws 270003
            if (OldJsonHexTextApplies)
            {
                Assert.Equal(expected, reader.GetDouble(0));
                if (RuntimeNumbers.ParseOverflowThrows)
                    GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(OverflowException), typeof(InvalidCastException));
                else
                    Assert.Equal(float.PositiveInfinity, reader.GetFloat(0));
            }
            else
            {
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
                GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(BinaryExpressions))]
    public async Task BinaryGuidDateTimeAndTimeSpanGettersFailAsync(string format, string sql)
    {
        // Given a GEOMETRY value in WKB or EWKB
        // When GetGuid, GetDateTime and GetTimeSpan read it
        await OnRowAsync(format, sql, reader =>
        {
            // Then the new driver throws 270003, and the old driver throws the exception of each result format
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => GetterMatrix.ReadTimeSpan(reader), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(Formats))]
    public async Task StructuredGettersFailAsync(string format)
    {
        // Given a GEOMETRY value and a NULL GEOMETRY in each output format
        // When GetArray, GetMap and GetObject read them
        await OnRowAsync(format, $"{PointSql}, {NullSql}", reader =>
        {
            // Then both drivers throw 270062, because the columns have no structured field metadata
            for (var ordinal = 0; ordinal < reader.FieldCount; ordinal++)
            {
                var column = ordinal;
                GetterMatrix.AssertSnowflakeError(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetArray<int>(column), newReader => newReader.GetArray<int>(column)),
                    270062);
                GetterMatrix.AssertSnowflakeError(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetMap<string, int>(column), newReader => newReader.GetMap<string, int>(column)),
                    270062);
                GetterMatrix.AssertSnowflakeError(
                    () => GetterMatrix.ReadStructured(reader, oldReader => oldReader.GetObject<object>(column), newReader => newReader.GetObject<object>(column)),
                    270062);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [MemberData(nameof(TextNulls))]
    public async Task TextNullIsDbNullAndEveryTypedGetterFailsAsync(string format, string typeName)
    {
        // Given a NULL GEOMETRY in GeoJSON, WKT or EWKT
        // When every getter reads it
        await OnRowAsync(format, NullSql + " AS VAL", reader =>
        {
            // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty,
            // and every typed and copy getter fails or copies nothing as this mode defines
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal(typeName, reader.GetDataTypeName(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["VAL"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));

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
    [MemberData(nameof(BinaryFormats))]
    public async Task BinaryNullIsDbNullAndEveryTypedGetterFailsAsync(string format)
    {
        // Given a NULL GEOMETRY in WKB or EWKB
        // When every getter reads it
        await OnRowAsync(format, NullSql + " AS VAL", reader =>
        {
            // Then IsDBNull is true, GetValue is DBNull, GetString is null, GetTextReader is empty, and every typed and copy
            // getter fails
            Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
            Assert.Equal("BINARY", reader.GetDataTypeName(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["VAL"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));

            GetterMatrix.AssertFails(() => reader.GetBytes(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetChars(0, 0, null, 0, 0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetStream(0), typeof(InvalidCastException), typeof(InvalidCastException));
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
    public async Task TableColumnReadsAsTheLiteralDoesAsync(string format)
    {
        var expected = ExpectedValues(format);
        var ct = TestContext.Current.CancellationToken;
        var tableName = $"UD_GEOMETRY_MATRIX_{Guid.NewGuid():N}";
        using var connection = await OpenAsync(format, ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            // Given a temporary GEOMETRY table with a point, an SRID 4326 point, a line string, a polygon and a NULL
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, G GEOMETRY)";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} (I, G) "
                + string.Join(" UNION ALL ", Expressions.Select((sql, index) => $"SELECT {index + 1}, {sql}"))
                + $" UNION ALL SELECT {Expressions.Length + 1}, NULL";
            Assert.Equal(Expressions.Length + 1, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            // When it is read in each output format, row by row and loaded into a DataTable
            command.CommandText = $"SELECT I, G FROM {tableName} ORDER BY I";
            using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
            {
                // Then each row reads as the literal does in that format, and the DataTable column has the format's field type
                foreach (var value in expected)
                {
                    Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                    Assert.False(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                    Assert.Equal(value, reader.GetValue(1));
                    Assert.Equal(value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));
                }

                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                Assert.True(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
                Assert.Same(DBNull.Value, reader.GetValue(1));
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

    [SnowflakeTheory]
    [InlineData(Wkt)]
    [InlineData(Wkb)]
    public async Task EveryRowOfAMultiChunkResultReadsItsValueAsync(string format)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(format, ct).ConfigureAwait(false);

        // Given 200,000 rows whose GEOMETRY is the point (id, id), in WKT and in WKB
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT id, TO_GEOMETRY('POINT(' || id || ' ' || id || ')') AS G "
            + $"FROM (SELECT seq8() AS id FROM TABLE(GENERATOR(ROWCOUNT => {LargeRowCount}))) ORDER BY id";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // When every row is read
        var rows = 0L;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            // Then every chunk reads the exact value of its row
            Assert.Equal(rows, reader.GetInt64(0));
            if (format == Wkt)
            {
                var coordinate = rows.ToString(CultureInfo.InvariantCulture);
                Assert.Equal($"POINT({coordinate} {coordinate})", reader.GetString(1));
            }
            else
            {
                Assert.Equal(PointWkbBytes(rows), Assert.IsType<byte[]>(reader.GetValue(1)));
            }

            rows++;
        }

        Assert.Equal(LargeRowCount, rows);
    }

    [SnowflakeFact]
    public async Task GermanCultureLeavesTheTextAndTheFailuresUnchangedAsync()
    {
        var original = CultureInfo.CurrentCulture;
        try
        {
            // Given a WKT point with fractional coordinates and a German current culture
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");

            // When the string and numeric getters read it
            await OnRowAsync(Wkt, PointSql, reader =>
            {
                // Then the text keeps its decimal points and GetDecimal and GetDouble still fail
                Assert.Equal("POINT(1820.12 890.56)", reader.GetString(0));
                Assert.Equal("POINT(1820.12 890.56)", Assert.IsType<string>(reader.GetValue(0)));
                GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
                GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            }, TestContext.Current.CancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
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
        command.CommandText = $"ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = '{format}'";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static object[] ExpectedValues(string format) =>
        format is Wkb or Ewkb
            ? BinaryRows.Where(row => row.Format == format).Select(static row => (object)FromHex(row.Hex)).ToArray()
            : TextRows.Where(row => row.Format == format).Select(static row => (object)row.Text).ToArray();

    private static byte[] PointWkbBytes(long coordinate)
    {
        var value = BitConverter.GetBytes((double)coordinate);
        if (!BitConverter.IsLittleEndian)
            Array.Reverse(value);
        return [0x01, 0x01, 0x00, 0x00, 0x00, .. value, .. value];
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
public sealed class GeometryGetterMatrixTest : GeometryGetterMatrixTestBase
{
    public GeometryGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class GeometryGetterMatrixOldConversionsTest : GeometryGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public GeometryGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
