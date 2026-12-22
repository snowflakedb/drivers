extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class VectorGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredTypeRead = 270061;
    private const int StructuredTypeReadDetailed = 270062;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected VectorGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    private static bool OldValuesApply => GetterMatrix.OldValuesApply(BehaviorDifference.OldDriverOnly("BD#vector-get-string-six-decimals"));

    private static bool OldArrowValuesApply => OldValuesApply && !ResultFormatLane.IsJson;

    private static bool OldElementTypesApply => GetterMatrix.OldValuesApply(BehaviorDifference.OldDriverOnly("BD#vector-get-array-element-types"));

    // Given a VECTOR(INT) column named V and a VECTOR(FLOAT) column named F
    // When their metadata is read
    // Then the field type is string, the Snowflake type name is VECTOR, and the schema table describes the columns
    [SnowflakeFact]
    public async Task MetadataIsVectorAsync()
    {
        await OnRowAsync("[1, 2, 3]::VECTOR(INT, 3) AS V, [1.5]::VECTOR(FLOAT, 1) AS F", reader =>
        {
            Assert.Equal(2, reader.FieldCount);
            Assert.Equal("V", reader.GetName(0));
            Assert.Equal(1, reader.GetOrdinal("F"));
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal(typeof(string), reader.GetFieldType(1));
            Assert.Equal("VECTOR", reader.GetDataTypeName(0));
            Assert.Equal("VECTOR", reader.GetDataTypeName(1));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var columns = table.Rows.Cast<DataRow>().ToArray();
            Assert.Equal(2, columns.Length);
            Assert.Equal(new object[] { "V", "F" }, columns.Select(static column => column[SchemaTableColumn.ColumnName]).ToArray());
            foreach (var column in columns)
            {
                Assert.Equal(0, column[SchemaTableColumn.ColumnSize]);
                Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
                Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
                Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
                Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
                Assert.Equal((int)SFDataType.VECTOR, Assert.IsType<int>(column[SchemaTableColumn.ProviderType]));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value under the en-US culture
    // When GetValue, the indexers, GetString, GetTextReader and GetFieldValue<string> read it
    // Then each returns the text: the JSON text with six decimals per float, or the old Arrow text where old values apply
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)", "[1,2,3]", "[1,2,3]", "[1,2,3]")]
    [InlineData("[-2147483648, 0, 2147483647]::VECTOR(INT, 3)", "[-2147483648,0,2147483647]", "[-2147483648,0,2147483647]", "[-2147483648,0,2147483647]")]
    [InlineData("[7]::VECTOR(INT, 1)", "[7]", "[7]", "[7]")]
    [InlineData("[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", "[1.500000,2.250000,-3.125000]", "[1.500000,2.250000,-3.125000]", "[1.500000,2.250000,-3.125000]")]
    [InlineData("[0.1, 1e10, 1e-10]::VECTOR(FLOAT, 3)", "[0.100000,10000000000.000000,0.000000]", "[0.100000,1E+10,1E-10]", "[0.100000,1E+10,1E-10]")]
    [InlineData("[1e30, -1e-30, 0]::VECTOR(FLOAT, 3)", "[1000000015047466219876688855040.000000,-0.000000,0.000000]", "[1E+30,-1E-30,0.000000]", "[1E+30,-1E-30,0.000000]")]
    [InlineData("[100000000, 0.5, 123456789.123]::VECTOR(FLOAT, 3)", "[100000000.000000,0.500000,123456792.000000]", "[100,000,000.000000,0.500000,123,456,792.000000]", "[1E+08,0.500000,1.234568E+08]")]
    public async Task GetStringIsTheTextOfTheElementsAsync(string sql, string jsonText, string arrowText, string frameworkArrowText)
    {
        await OnRowAsync(sql + " AS V", reader =>
        {
            var expected = Text(jsonText, arrowText, frameworkArrowText);
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.False(reader.IsDBNull(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<string>(reader[0]));
            Assert.Equal(expected, Assert.IsType<string>(reader["V"]));
            Assert.Equal(expected, reader.GetString(0));
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
            using var text = reader.GetTextReader(0);
            Assert.Equal(expected, text.ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value under the en-US culture
    // When GetBytes, GetStream and GetChars read it
    // Then the bytes are the UTF-8 of the text for this mode and the characters are that text
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)", "[1,2,3]", "[1,2,3]")]
    [InlineData("[0.1, 1e10, 1e-10]::VECTOR(FLOAT, 3)", "[0.100000,10000000000.000000,0.000000]", "[0.100000,1E+10,1E-10]")]
    public async Task GetBytesAndGetCharsFollowTheStringAsync(string sql, string jsonText, string arrowText)
    {
        await OnRowAsync(sql, reader =>
        {
            var expected = Text(jsonText, arrowText, arrowText);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(expected));
            GetterMatrix.AssertChars(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetBytes and GetChars copy it from every data offset into a partial buffer at buffer offset 1
    // Then each call copies the part of the text that fits and leaves the rest of the buffer untouched
    [SnowflakeFact]
    public async Task GetBytesAndGetCharsCopyEveryWindowAsync()
    {
        await OnRowAsync("[1.5, -2]::VECTOR(FLOAT, 2)", reader =>
        {
            AssertCopyWindows(reader, 0, "[1.500000,-2.000000]");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetChar reads it
    // Then old values return '[', the first character of the text, and the new driver otherwise throws error 270003
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)")]
    [InlineData("[1.5]::VECTOR(FLOAT, 1)")]
    public async Task GetCharIsTheOpeningBracketOnlyWhereOldValuesApplyAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (GetterMatrix.OldValuesApply(BehaviorDifference.OldDriverOnly("BD#vector-get-char-get-boolean-throw")))
                Assert.Equal('[', reader.GetChar(0));
            else
                AssertConversionError(reader, () => reader.GetChar(0), "Char", isNull: false);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetBoolean reads it
    // Then a JSON result with old values returns false, the old driver's Arrow result throws InvalidCastException,
    // and the new driver otherwise throws error 270003
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)")]
    [InlineData("[1.5]::VECTOR(FLOAT, 1)")]
    public async Task GetBooleanIsFalseOnlyForOldJsonAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            if (ResultFormatLane.IsJson && GetterMatrix.OldValuesApply(BehaviorDifference.OldDriverOnly("BD#vector-get-char-get-boolean-throw")))
                Assert.False(reader.GetBoolean(0));
            else if (BehaviorDifference.OldDriverOnly("BD#vector-get-char-get-boolean-throw"))
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
            else
                AssertConversionError(reader, () => reader.GetBoolean(0), "Boolean", isNull: false);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When the numeric getters read it
    // Then the new driver throws error 270003, and the old driver throws FormatException, except for the Arrow GetByte,
    // which throws InvalidCastException
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)")]
    [InlineData("[1.5]::VECTOR(FLOAT, 1)")]
    public async Task NumericGettersFailAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(FormatException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetGuid, GetDateTime and GetTimeSpan read it
    // Then the new driver throws error 270003; the old driver throws FormatException for GetGuid and the Arrow
    // GetDateTime, and error 270003 for the JSON GetDateTime and GetTimeSpan
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)")]
    [InlineData("[1.5]::VECTOR(FLOAT, 1)")]
    public async Task GuidDateTimeAndTimeSpanFailAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(FormatException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetFieldValue reads it
    // Then string and object return the text, and every other T throws InvalidCastException
    [SnowflakeFact]
    public async Task GetFieldValueCastsGetValueAsync()
    {
        await OnRowAsync("[1, 2, 3]::VECTOR(INT, 3)", reader =>
        {
            AssertFieldValueCastsGetValue(reader, "[1,2,3]");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(INT) value
    // When GetArray<int> and GetArray<long> read it
    // Then each returns the elements on both drivers in every mode
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)", new[] { 1, 2, 3 })]
    [InlineData("[-2147483648, 0, 2147483647]::VECTOR(INT, 3)", new[] { -2147483648, 0, 2147483647 })]
    [InlineData("[7]::VECTOR(INT, 1)", new[] { 7 })]
    public async Task GetArrayOfIntOrLongReadsAnIntVectorAsync(string sql, int[] expected)
    {
        await OnRowAsync(sql, reader =>
        {
            Assert.Equal(expected, GetterMatrix.ReadArray<int>(reader));
            Assert.Equal(expected.Select(static value => (long)value).ToArray(), GetterMatrix.ReadArray<long>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(FLOAT) value whose elements are exact in six decimals
    // When GetArray<float> and GetArray<double> read it
    // Then each returns the elements on both drivers in every mode
    [SnowflakeFact]
    public async Task GetArrayOfFloatOrDoubleReadsAFloatVectorAsync()
    {
        await OnRowAsync("[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", reader =>
        {
            Assert.Equal(new[] { 1.5f, 2.25f, -3.125f }, GetterMatrix.ReadArray<float>(reader));
            Assert.Equal(new[] { 1.5d, 2.25d, -3.125d }, GetterMatrix.ReadArray<double>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [0.1, 1e10, 1e-10]
    // When GetArray<float> and GetArray<double> read it
    // Then each returns the value of the six-decimal text on both drivers in every mode, and a JSON result reads 1e-10 as 0
    [SnowflakeFact]
    public async Task GetArrayOfFloatOrDoubleReadsTheValueOfTheSixDecimalTextAsync()
    {
        await OnRowAsync("[0.1, 1e10, 1e-10]::VECTOR(FLOAT, 3)", reader =>
        {
            Assert.Equal(new[] { 0.1f, 1e10f, ResultFormatLane.IsJson ? 0f : 1e-10f }, GetterMatrix.ReadArray<float>(reader));
            Assert.Equal(new[] { 0.1d, 1e10d, ResultFormatLane.IsJson ? 0d : 1e-10d }, GetterMatrix.ReadArray<double>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(FLOAT) holding the smallest normal float in a JSON result
    // When GetArray reads it
    // Then the element is zero, because the text carries six decimals
    [SnowflakeFact]
    public async Task GetArrayReadsTheSmallestNormalFloatAsZeroInAJsonResultAsync()
    {
        Skip.When(!ResultFormatLane.IsJson, "Only a JSON result carries a VECTOR(FLOAT) element as six decimals.");

        await OnRowAsync("[1.1754944e-38]::VECTOR(FLOAT, 1)", reader =>
        {
            Assert.Equal(new[] { 0f }, GetterMatrix.ReadArray<float>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [1e30, -1e-30, 0]
    // When GetArray<float> and GetArray<double> read it
    // Then each driver returns the elements, which a JSON result carries as six decimals, so -1e-30 reads as +0 there
    [SnowflakeFact]
    public async Task GetArrayReadsAFloatPastTheDecimalRangeAsync()
    {
        await OnRowAsync("[1e30, -1e-30, 0]::VECTOR(FLOAT, 3)", reader =>
        {
            if (ResultFormatLane.IsJson)
            {
                var floats = Assert.IsType<float[]>(GetterMatrix.ReadArray<float>(reader));
                var doubles = Assert.IsType<double[]>(GetterMatrix.ReadArray<double>(reader));
                Assert.Equal(new[] { 1e30f, 0f, 0f }, floats);
                Assert.Equal(new[] { 1.0000000150474662E+30d, 0d, 0d }, doubles);
                Assert.Equal(0L, BitConverter.DoubleToInt64Bits(floats[1]));
                Assert.Equal(0L, BitConverter.DoubleToInt64Bits(doubles[1]));
            }
            else
            {
                Assert.Equal(new[] { 1e30f, -1e-30f, 0f }, GetterMatrix.ReadArray<float>(reader));
                Assert.Equal(new[] { OldArrowValuesApply ? 1e30d : 1.0000000150474662E+30d, -1e-30d, 0d }, GetterMatrix.ReadArray<double>(reader));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [100000000, 0.5, 123456789.123] under the en-US culture
    // When GetArray<float> and GetArray<double> read it
    // Then the new driver returns the elements, which the old Arrow text on .NET Framework rounds to seven digits,
    // and the old driver's Arrow result throws error 270061 on the group separator
    [SnowflakeFact]
    public async Task GetArrayReadsAFloatOfEightDigitsAsync()
    {
        await OnRowAsync("[100000000, 0.5, 123456789.123]::VECTOR(FLOAT, 3)", reader =>
        {
            if (BehaviorDifference.OldDriverOnly("BD#vector-get-array-arrow-text-parse") && !ResultFormatLane.IsJson)
            {
                AssertOldStructuredReadFails(() => GetterMatrix.ReadArray<float>(reader));
                AssertOldStructuredReadFails(() => GetterMatrix.ReadArray<double>(reader));
            }
            else if (OldArrowValuesApply && !RuntimeNumbers.SingleTextIsShortest)
            {
                Assert.Equal(new[] { 100000000f, 0.5f, 123456800f }, GetterMatrix.ReadArray<float>(reader));
                Assert.Equal(new[] { 100000000d, 0.5d, 123456800d }, GetterMatrix.ReadArray<double>(reader));
            }
            else
            {
                Assert.Equal(new[] { 100000000f, 0.5f, 123456792f }, GetterMatrix.ReadArray<float>(reader));
                Assert.Equal(new[] { 100000000d, 0.5d, 123456792d }, GetterMatrix.ReadArray<double>(reader));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(INT) value
    // When GetArray reads it as float, double, decimal, object, string or a nullable float, double or decimal
    // Then both drivers throw error 270062 because a fixed element cannot be read into that type
    [SnowflakeFact]
    public async Task GetArrayOfAnotherElementTypeFailsForAnIntVectorAsync()
    {
        await OnRowAsync("[1, 2, 3]::VECTOR(INT, 3)", reader =>
        {
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<float>(reader), "fixed", "System.Single");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<double>(reader), "fixed", "System.Double");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<decimal>(reader), "fixed", "System.Decimal");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<object>(reader), "fixed", "System.Object");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<string>(reader), "fixed", "System.String");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<float?>(reader), "fixed", "System.Nullable`1[System.Single]");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<double?>(reader), "fixed", "System.Nullable`1[System.Double]");
            AssertElementTypeFails(reader, () => GetterMatrix.ReadArray<decimal?>(reader), "fixed", "System.Nullable`1[System.Decimal]");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(INT) value
    // When GetArray reads it as each narrow integer type and each nullable integer type
    // Then every driver and mode returns the elements
    [SnowflakeFact]
    public async Task GetArrayOfANarrowOrNullableIntegerTypeReadsTheElementsAsync()
    {
        await OnRowAsync("[1, 2, 3]::VECTOR(INT, 3)", reader =>
        {
            Assert.Equal(new short[] { 1, 2, 3 }, GetterMatrix.ReadArray<short>(reader));
            Assert.Equal(new ushort[] { 1, 2, 3 }, GetterMatrix.ReadArray<ushort>(reader));
            Assert.Equal(new byte[] { 1, 2, 3 }, GetterMatrix.ReadArray<byte>(reader));
            Assert.Equal(new sbyte[] { 1, 2, 3 }, GetterMatrix.ReadArray<sbyte>(reader));
            Assert.Equal(new int?[] { 1, 2, 3 }, GetterMatrix.ReadArray<int?>(reader));
            Assert.Equal(new long?[] { 1, 2, 3 }, GetterMatrix.ReadArray<long?>(reader));
            Assert.Equal(new short?[] { 1, 2, 3 }, GetterMatrix.ReadArray<short?>(reader));
            Assert.Equal(new ushort?[] { 1, 2, 3 }, GetterMatrix.ReadArray<ushort?>(reader));
            Assert.Equal(new byte?[] { 1, 2, 3 }, GetterMatrix.ReadArray<byte?>(reader));
            Assert.Equal(new sbyte?[] { 1, 2, 3 }, GetterMatrix.ReadArray<sbyte?>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(INT) value [15, 2, -7]
    // When GetArray reads it as byte, ushort or byte?
    // Then the error names the failing element, $[2], on every driver and mode
    [SnowflakeFact]
    public async Task GetArrayOfANarrowIntegerTypeNamesTheFailingElementAsync()
    {
        await OnRowAsync("[15, 2, -7]::VECTOR(INT, 3)", reader =>
        {
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<byte>(reader), index: 2);
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<ushort>(reader), index: 2);
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<byte?>(reader), index: 2);
            Assert.Equal(new short[] { 15, 2, -7 }, GetterMatrix.ReadArray<short>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(INT) value [-2147483648, 0, 2147483647]
    // When GetArray reads it as each narrow integer type
    // Then every driver and mode throws error 270061
    [SnowflakeFact]
    public async Task GetArrayOfANarrowIntegerTypeFailsForAnElementOutsideItAsync()
    {
        await OnRowAsync("[-2147483648, 0, 2147483647]::VECTOR(INT, 3)", reader =>
        {
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<short>(reader));
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<ushort>(reader));
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<byte>(reader));
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<sbyte>(reader));
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<short?>(reader));
            AssertNarrowElementFails(reader, () => GetterMatrix.ReadArray<byte?>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [15, 2, -7]
    // When GetArray reads it as an integer type or a nullable integer type
    // Then default mode returns the elements that fit the type and throws error 270061 for the types they do not fit,
    // while the old driver and old-conversions mode throw error 270061 for every integer type
    [SnowflakeFact]
    public async Task GetArrayOfAnIntegerTypeReadsAWholeNumberFloatVectorOnlyInDefaultModeAsync()
    {
        await OnRowAsync("[15, 2, -7]::VECTOR(FLOAT, 3)", reader =>
        {
            if (OldElementTypesApply)
            {
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<int>(reader));
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<long>(reader));
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<short>(reader));
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<sbyte>(reader));
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<int?>(reader));
            }
            else
            {
                Assert.Equal(new[] { 15, 2, -7 }, GetterMatrix.ReadArray<int>(reader));
                Assert.Equal(new[] { 15L, 2L, -7L }, GetterMatrix.ReadArray<long>(reader));
                Assert.Equal(new short[] { 15, 2, -7 }, GetterMatrix.ReadArray<short>(reader));
                Assert.Equal(new sbyte[] { 15, 2, -7 }, GetterMatrix.ReadArray<sbyte>(reader));
                Assert.Equal(new int?[] { 15, 2, -7 }, GetterMatrix.ReadArray<int?>(reader));
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<byte>(reader), index: 2);
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<ushort>(reader), index: 2);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [3000000000, 4]
    // When GetArray reads it as int and as long
    // Then default mode throws error 270061 for int and returns the elements for long
    [SnowflakeFact]
    public async Task GetArrayOfAnIntegerTypeFailsForAnElementOutsideItInAFloatVectorAsync()
    {
        await OnRowAsync("[3000000000, 4]::VECTOR(FLOAT, 2)", reader =>
        {
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<int>(reader));
            if (OldElementTypesApply)
                AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<long>(reader));
            else
                Assert.Equal(new[] { 3000000000L, 4L }, GetterMatrix.ReadArray<long>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(FLOAT) value with a fractional element
    // When GetArray reads it as int, long, short, int? or string
    // Then every driver and mode throws error 270061
    [SnowflakeFact]
    public async Task GetArrayOfAnIntegerOrStringTypeFailsForAFloatVectorWithAFractionAsync()
    {
        await OnRowAsync("[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", reader =>
        {
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<int>(reader));
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<long>(reader));
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<short>(reader));
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<int?>(reader));
            AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<string>(reader), arrayLevel: true);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(FLOAT) value
    // When GetArray reads it as float? or double?
    // Then every driver and mode returns the elements
    [SnowflakeFact]
    public async Task GetArrayOfANullableFloatReadsTheElementsAsync()
    {
        await OnRowAsync("[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", reader =>
        {
            Assert.Equal(new float?[] { 1.5f, 2.25f, -3.125f }, GetterMatrix.ReadArray<float?>(reader));
            Assert.Equal(new double?[] { 1.5d, 2.25d, -3.125d }, GetterMatrix.ReadArray<double?>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR(FLOAT) value
    // When GetArray reads it as decimal, decimal? or object
    // Then every driver and mode returns the elements, decimals without trailing zeros
    [SnowflakeFact]
    public async Task GetArrayOfDecimalOrObjectReadsTheElementsAsync()
    {
        await OnRowAsync("[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", reader =>
        {
            var decimals = Assert.IsType<decimal[]>(GetterMatrix.ReadArray<decimal>(reader));
            Assert.Equal(new[] { "1.5", "2.25", "-3.125" }, decimals.Select(static value => value.ToString(CultureInfo.InvariantCulture)).ToArray());
            Assert.Equal(new decimal?[] { 1.5m, 2.25m, -3.125m }, GetterMatrix.ReadArray<decimal?>(reader));
            Assert.Equal(new object[] { 1.5m, 2.25m, -3.125m }, GetterMatrix.ReadArray<object>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given VECTOR(FLOAT) values with elements below 0.0001 and from 1E+15 in magnitude
    // When GetArray reads them as decimal and object
    // Then such an element reads as a double object; as decimal it reads in default mode when it fits and fails in the
    // old driver and old-conversions mode, with error 270061; a JSON result reads 1e-10 as 0
    [SnowflakeFact]
    public async Task GetArrayOfDecimalOrObjectReadsAnExponentElementAsADoubleObjectAsync()
    {
        const string SelectList = "[0.1, 1e10, 1e-10]::VECTOR(FLOAT, 3), [1e30, -1e-30, 0]::VECTOR(FLOAT, 3), [0.00005, 0.0001]::VECTOR(FLOAT, 2)";
        await OnRowAsync(SelectList, reader =>
        {
            if (!OldElementTypesApply)
            {
                var small = ResultFormatLane.IsJson ? 0m : 0.0000000001m;
                var smallObject = ResultFormatLane.IsJson ? 0m : (object)1e-10d;
                Assert.Equal(new[] { 0.1m, 10000000000m, small }, GetterMatrix.ReadArray<decimal>(reader));
                Assert.Equal(new object[] { 0.1m, 10000000000m, smallObject }, GetterMatrix.ReadArray<object>(reader));
                AssertExponentElementFailsAsDecimal(reader, 1);
                Assert.Equal(new object[] { 1.0000000150474662E+30d, ResultFormatLane.IsJson ? 0m : (object)-1e-30d, 0m }, GetterMatrix.ReadArray<object>(reader, 1));
                Assert.Equal(new[] { 0.00005m, 0.0001m }, GetterMatrix.ReadArray<decimal>(reader, 2));
                Assert.Equal(new object[] { 5E-05d, 0.0001m }, GetterMatrix.ReadArray<object>(reader, 2));
            }
            else if (ResultFormatLane.IsJson)
            {
                Assert.Equal(new[] { 0.1m, 10000000000m, 0m }, GetterMatrix.ReadArray<decimal>(reader));
                Assert.Equal(new object[] { 0.1m, 10000000000m, 0m }, GetterMatrix.ReadArray<object>(reader));
                AssertExponentElementFailsAsDecimal(reader, 1);
                Assert.Equal(new object[] { 1.0000000150474662E+30d, 0m, 0m }, GetterMatrix.ReadArray<object>(reader, 1));
                AssertExponentElementFailsAsDecimal(reader, 2);
                Assert.Equal(new object[] { 5E-05d, 0.0001m }, GetterMatrix.ReadArray<object>(reader, 2));
            }
            else
            {
                AssertExponentElementFailsAsDecimal(reader, 0, index: 2);
                Assert.Equal(new object[] { 0.1m, 10000000000m, 1e-10d }, GetterMatrix.ReadArray<object>(reader));
                AssertExponentElementFailsAsDecimal(reader, 1);
                Assert.Equal(new object[] { 1e30d, -1e-30d, 0m }, GetterMatrix.ReadArray<object>(reader, 1));
                AssertExponentElementFailsAsDecimal(reader, 2);
                Assert.Equal(new object[] { 5E-05d, 0.0001m }, GetterMatrix.ReadArray<object>(reader, 2));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a VECTOR value
    // When GetMap and GetObject read it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("[1, 2, 3]::VECTOR(INT, 3)")]
    [InlineData("NULL::VECTOR(FLOAT, 3)")]
    public async Task GetMapAndGetObjectFailAsync(string sql)
    {
        await OnRowAsync(sql, reader =>
        {
            AssertStructuredReadFails(
                reader,
                () => ReadStructured(reader, static oldReader => oldReader.GetMap<string, int>(0), static newReader => newReader.GetMap<string, int>(0)),
                "when getting a map",
                "Method GetMap<System.String, System.Int32> can be used only for structured map",
                fromConverter: false);
            AssertStructuredReadFails(
                reader,
                () => ReadStructured(reader, static oldReader => oldReader.GetObject<object>(0), static newReader => newReader.GetObject<object>(0)),
                "when getting an object",
                "Method GetObject<System.Object> can be used only for structured object",
                fromConverter: false);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL VECTOR value
    // When every getter reads it
    // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty, GetArray
    // is null for every element type, and every typed and copy getter fails or copies nothing as this mode defines
    [SnowflakeTheory]
    [InlineData("NULL::VECTOR(INT, 3)")]
    [InlineData("NULL::VECTOR(FLOAT, 3)")]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync(string sql)
    {
        await OnRowAsync(sql + " AS V", reader =>
        {
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["V"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            AssertFieldValueCastsGetValue(reader, null);
            Assert.Null(GetterMatrix.ReadArray<int>(reader));
            Assert.Null(GetterMatrix.ReadArray<long>(reader));
            Assert.Null(GetterMatrix.ReadArray<float>(reader));
            Assert.Null(GetterMatrix.ReadArray<double>(reader));
            Assert.Null(GetterMatrix.ReadArray<decimal>(reader));
            Assert.Null(GetterMatrix.ReadArray<short>(reader));
            Assert.Null(GetterMatrix.ReadArray<int?>(reader));
            Assert.Null(GetterMatrix.ReadArray<object>(reader));
            Assert.Null(GetterMatrix.ReadArray<string>(reader));

            AssertNullCopies(reader);

            GetterMatrix.AssertFails(() => reader.GetBoolean(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetByte(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt16(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt32(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetInt64(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDouble(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetFloat(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(InvalidCastException), typeof(InvalidCastException));
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(InvalidCastException), typeof(ArgumentNullException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the VECTOR(FLOAT) value [1.5, 2.25, -3.125] and the pl-PL culture
    // When GetString and GetArray<float> read it
    // Then the text is invariant except the old Arrow text, which uses decimal commas, and GetArray returns three
    // elements except on the old driver's Arrow result, which splits each element at its decimal comma
    [SnowflakeFact]
    public async Task OnlyOldArrowTextFollowsAPolishCultureAsync()
    {
        await OnRowInCultureAsync(CultureInfo.GetCultureInfo("pl-PL"), "[1.5, 2.25, -3.125]::VECTOR(FLOAT, 3)", reader =>
        {
            Assert.Equal(OldArrowValuesApply ? "[1,500000,2,250000,-3,125000]" : "[1.500000,2.250000,-3.125000]", reader.GetString(0));
            if (BehaviorDifference.OldDriverOnly("BD#vector-get-array-arrow-text-parse") && !ResultFormatLane.IsJson)
                Assert.Equal(new[] { 1f, 500000f, 2f, 250000f, -3f, 125000f }, GetterMatrix.ReadArray<float>(reader));
            else
                Assert.Equal(new[] { 1.5f, 2.25f, -3.125f }, GetterMatrix.ReadArray<float>(reader));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given VECTOR(INT) and VECTOR(FLOAT) values with negative elements and a culture whose negative sign is U+2212
    // When GetString reads them
    // Then the text uses a hyphen-minus except the old Arrow text, which uses the culture's negative sign
    [SnowflakeFact]
    public async Task OnlyOldArrowTextUsesTheCultureNegativeSignAsync()
    {
        await OnRowInCultureAsync(TestCultures.UnicodeMinus(), "[-5, 7]::VECTOR(INT, 2), [-3.125]::VECTOR(FLOAT, 1)", reader =>
        {
            if (OldArrowValuesApply)
            {
                Assert.Equal("[\u22125,7]", reader.GetString(0));
                Assert.Equal("[\u22123.125000]", reader.GetString(1));
            }
            else
            {
                Assert.Equal("[-5,7]", reader.GetString(0));
                Assert.Equal("[-3.125000]", reader.GetString(1));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a row that mixes VECTOR columns with NUMBER, TEXT and a NULL VECTOR
    // When GetValues copies it and each column is read
    // Then each VECTOR column reads its own text and elements, and the other columns keep their own types
    [SnowflakeFact]
    public async Task MixedRowReadsEachColumnAsync()
    {
        const string SelectList = "[1, 2]::VECTOR(INT, 2) AS V1, 42 AS N, 'abc' AS S, NULL::VECTOR(INT, 2) AS V2, [2.5]::VECTOR(FLOAT, 1) AS V3";
        await OnRowAsync(SelectList, reader =>
        {
            Assert.Equal(
                new[] { typeof(string), typeof(long), typeof(string), typeof(string), typeof(string) },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetFieldType).ToArray());
            Assert.Equal(
                new[] { "VECTOR", "FIXED", "TEXT", "VECTOR", "VECTOR" },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetDataTypeName).ToArray());

            var values = new object[5];
            Assert.Equal(5, reader.GetValues(values));
            Assert.Equal(new object[] { "[1,2]", 42L, "abc", DBNull.Value, "[2.500000]" }, values);

            var narrow = new object[2];
            Assert.Equal(2, reader.GetValues(narrow));
            Assert.Equal(new object[] { "[1,2]", 42L }, narrow);

            Assert.Equal(new[] { 1, 2 }, GetterMatrix.ReadArray<int>(reader, 0));
            Assert.Null(GetterMatrix.ReadArray<int>(reader, 3));
            Assert.Equal(new[] { 2.5f }, GetterMatrix.ReadArray<float>(reader, 4));
            Assert.Equal(42L, reader.GetInt64(1));
            Assert.Equal("abc", reader.GetString(2));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given rows with a VECTOR value, a NULL and another VECTOR value
    // When they are read with ReadAsync, IsDBNullAsync and GetFieldValueAsync
    // Then the async reads return what the sync reads return
    [SnowflakeFact]
    public async Task AsyncReadsReturnTheTextAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT 1 AS I, [1, 2]::VECTOR(INT, 2) AS V UNION ALL SELECT 2, NULL UNION ALL SELECT 3, [3, 4]::VECTOR(INT, 2) ORDER BY I";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.False(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
        Assert.Equal("[1,2]", await reader.GetFieldValueAsync<string>(1, ct).ConfigureAwait(false));
        Assert.Equal("[1,2]", Assert.IsType<string>(await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false)));
        await Assert.ThrowsAsync<InvalidCastException>(() => reader.GetFieldValueAsync<int[]>(1, ct)).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.True(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
        Assert.Same(DBNull.Value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(new[] { 3, 4 }, GetterMatrix.ReadArray<int>(reader, 1));

        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    // Given a query whose first value is a VECTOR or a NULL VECTOR
    // When ExecuteScalar and ExecuteScalarAsync run it
    // Then they return the text, or DBNull for NULL
    [SnowflakeTheory]
    [InlineData("SELECT [1, 2, 3]::VECTOR(INT, 3), 7", "[1,2,3]")]
    [InlineData("SELECT NULL::VECTOR(FLOAT, 2)", null)]
    public async Task ExecuteScalarReturnsTheTextAsync(string sql, string? expected)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = sql;

        var scalar = command.ExecuteScalar();
        var scalarAsync = await command.ExecuteScalarAsync(ct).ConfigureAwait(false);

        Assert.Equal(expected ?? (object)DBNull.Value, scalar);
        Assert.Equal(expected ?? (object)DBNull.Value, scalarAsync);
    }

    // Given rows with a VECTOR value, a NULL and another VECTOR value
    // When DataTable.Load reads them into a new table, with and without constraints
    // Then the zero schema ColumnSize of the VECTOR column rejects the text unless constraints are off, where the column is typed string and holds the text
    [SnowflakeFact]
    public async Task DataTableLoadRejectsTheTextUnlessConstraintsAreOffAsync()
    {
        const string sql = "SELECT column1 AS I, IFF(column1 = 2, NULL, [column1, -column1]::VECTOR(INT, 2)) AS V FROM VALUES (1), (2), (3) ORDER BY I";
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = sql;

        using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
        {
            Assert.Throws<ConstraintException>(() => new DataTable().Load(reader));
        }

        using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
        {
            using var dataSet = new DataSet { EnforceConstraints = false };
            var table = dataSet.Tables.Add();
            table.Load(reader);

            var column = Assert.IsType<DataColumn>(table.Columns["V"]);
            Assert.Equal(typeof(string), column.DataType);
            Assert.Equal(0, column.MaxLength);
            Assert.Equal(new object[] { "[1,-1]", DBNull.Value, "[3,-3]" }, table.Rows.Cast<DataRow>().Select(static row => row["V"]).ToArray());
        }
    }

    // Given a temporary table with VECTOR(INT, 3) and VECTOR(FLOAT, 3) columns holding values and NULLs
    // When each row is read with every getter
    // Then each getter reads the table value as it reads a literal
    [SnowflakeFact]
    public async Task TableColumnReadsAsTheLiteralDoesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = $"UD_VECTOR_MATRIX_{Guid.NewGuid():N}";
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, IV VECTOR(INT, 3), FV VECTOR(FLOAT, 3))";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} SELECT 1, [1, 2, 3]::VECTOR(INT, 3), [1.5, 2.25, -3.125]::VECTOR(FLOAT, 3) "
                + "UNION ALL SELECT 2, NULL, NULL";
            Assert.Equal(2, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            command.CommandText = $"SELECT IV, FV FROM {tableName} ORDER BY I";
            using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.Equal("VECTOR", reader.GetDataTypeName(0));
            Assert.Equal("VECTOR", reader.GetDataTypeName(1));

            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal("[1,2,3]", reader.GetString(0));
            Assert.Equal("[1.500000,2.250000,-3.125000]", reader.GetString(1));
            Assert.Equal(new[] { 1, 2, 3 }, GetterMatrix.ReadArray<int>(reader, 0));
            Assert.Equal(new[] { 1.5f, 2.25f, -3.125f }, GetterMatrix.ReadArray<float>(reader, 1));
            GetterMatrix.AssertChars(reader, 1, "[1.500000,2.250000,-3.125000]");

            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.True(reader.IsDBNull(0));
            Assert.True(reader.IsDBNull(1));
            Assert.Null(reader.GetString(1));
            Assert.Null(GetterMatrix.ReadArray<float>(reader, 1));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    private static string Text(string jsonText, string arrowText, string frameworkArrowText) =>
        !OldArrowValuesApply ? jsonText
        : RuntimeNumbers.SingleTextIsShortest ? arrowText
        : frameworkArrowText;

    private Task OnRowAsync(string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        OnRowInCultureAsync(CultureInfo.GetCultureInfo("en-US"), selectList, assert, cancellationToken);

    private Task OnRowInCultureAsync(CultureInfo culture, string selectList, Action<DbDataReader> assert, CancellationToken cancellationToken) =>
        GetterMatrix.OnRowInCultureAsync(_fixture, _output, culture, selectList, assert, cancellationToken);

    private async Task<ISnowflakeDbConnection> OpenAsync(CancellationToken cancellationToken)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static void AssertNullCopies(DbDataReader reader)
    {
        if (BehaviorDifference.OldDriverOnly("BD#reader-copy-getters-on-null-throw") && ResultFormatLane.IsJson)
        {
            Assert.Throws<NullReferenceException>(() => reader.GetChar(0));
            Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, new byte[1], 0, 1));
            Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, new char[1], 0, 1));
            Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
        }
        else if (BehaviorDifference.OldDriverOnly("BD#reader-copy-getters-on-null-throw"))
        {
            Assert.Throws<InvalidCastException>(() => reader.GetChar(0));
            AssertArrowNullCopiesNothing(reader);
        }
        else if (OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson)
        {
            AssertConversionError(reader, () => reader.GetChar(0), "Char", isNull: true);
            AssertArrowNullCopiesNothing(reader);
        }
        else
        {
            AssertConversionError(reader, () => reader.GetChar(0), "Char", isNull: true);
            AssertConversionError(reader, () => reader.GetBytes(0, 0, null, 0, 0), "Byte[]", isNull: true);
            AssertConversionError(reader, () => reader.GetChars(0, 0, null, 0, 0), "Char[]", isNull: true);
            AssertConversionError(reader, () => reader.GetBytes(0, 0, new byte[1], 0, 1), "Byte[]", isNull: true);
            AssertConversionError(reader, () => reader.GetChars(0, 0, new char[1], 0, 1), "Char[]", isNull: true);
            AssertConversionError(reader, () => reader.GetStream(0), "Byte[]", isNull: true);
        }
    }

    private static void AssertArrowNullCopiesNothing(DbDataReader reader)
    {
        Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
        var bytes = new byte[] { 7 };
        var chars = new[] { '#' };
        Assert.Equal(0L, reader.GetBytes(0, 0, bytes, 0, 1));
        Assert.Equal(0L, reader.GetChars(0, 0, chars, 0, 1));
        Assert.Equal(new byte[] { 7 }, bytes);
        Assert.Equal(new[] { '#' }, chars);
        using var stream = reader.GetStream(0);
        Assert.Equal(0L, stream.Length);
        Assert.Equal(-1, stream.ReadByte());
    }

    private static void AssertCopyWindows(DbDataReader reader, int ordinal, string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        for (var offset = 0; offset <= text.Length; offset++)
        {
            for (var length = 0; length <= text.Length + 1; length++)
            {
                var count = Math.Min(length, text.Length - offset);

                var byteBuffer = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Assert.Equal(count, reader.GetBytes(ordinal, offset, byteBuffer, 1, length));
                var expectedBytes = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Array.Copy(bytes, offset, expectedBytes, 1, count);
                Assert.Equal(expectedBytes, byteBuffer);

                var charBuffer = Enumerable.Repeat('#', length + 1).ToArray();
                Assert.Equal(count, reader.GetChars(ordinal, offset, charBuffer, 1, length));
                var expectedChars = Enumerable.Repeat('#', length + 1).ToArray();
                text.CopyTo(offset, expectedChars, 1, count);
                Assert.Equal(expectedChars, charBuffer);
            }
        }
    }

    // GetFieldValue<T> is DbDataReader's cast of GetValue on both drivers, so only string and object read a VECTOR,
    // although GetArray reads its elements.
    private static void AssertFieldValueCastsGetValue(DbDataReader reader, string? expected)
    {
        if (expected is not null)
        {
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        }
        else
        {
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
        }

        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int[]>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<float[]>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
    }

    private static void AssertConversionError(DbDataReader reader, Action read, string target, bool isNull)
    {
        var queryId = Assert.IsType<SnowflakeDbDataReader>(reader).GetQueryId();
        Assert.True(Guid.TryParse(queryId, out _), $"Expected a query id, got '{queryId}'");
        var error = Assert.Throws<SnowflakeDataConversionException>(read);
        Assert.Equal(InvalidDataConversion, error.ErrorCode);
        Assert.Null(error.SqlState);
        Assert.Equal(queryId, error.QueryId);
        Assert.Null(error.InnerException);
        Assert.Equal(
            $"Error: Failed to convert data {(isNull ? "NULL" : "[value hidden]")} from type VECTOR to type {target}. SqlState: , VendorCode: 270003, QueryId: {queryId}",
            error.Message);
    }

    private static void AssertElementTypeFails(DbDataReader reader, Action read, string subtype, string elementType, int index = 0) =>
        AssertStructuredReadFails(reader, read, $"when reading path $[{index}]", $"Could not read {subtype} type into {elementType}", fromConverter: true);

    private static void AssertStructuredReadFails(DbDataReader reader, Action read, string context, string detail, bool fromConverter)
    {
        var message = $"Error: Failed to read structured type {context}. \\n : Error : {detail} SqlState: , VendorCode: 270062, QueryId: ";
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var error = Assert.Throws<OldSnowflakeDbException>(read);
            Assert.Equal(StructuredTypeReadDetailed, error.ErrorCode);
            Assert.Equal(message, error.Message);
        }
        else
        {
            var queryId = fromConverter ? Assert.IsType<SnowflakeDbDataReader>(reader).GetQueryId() : string.Empty;
            var exception = Assert.Throws<SnowflakeDataConversionException>(read);
            Assert.Equal(StructuredTypeReadDetailed, exception.ErrorCode);
            Assert.Null(exception.SqlState);
            Assert.Null(exception.InnerException);
            Assert.Equal(message + queryId, exception.Message);
        }
    }

    private static void AssertNarrowElementFails(DbDataReader reader, Action read, int index = 0) =>
        AssertStructuredReadErrorFails(reader, read, $"when reading path $[{index}]");

    private static void AssertFloatElementFails(DbDataReader reader, Action read, int index = 0, bool arrayLevel = false) =>
        AssertStructuredReadErrorFails(
            reader,
            read,
            arrayLevel || TestDriver.Current == TestDriver.Kind.Old || OldConversionsFlag.IsEnabled
                ? "when getting an array"
                : $"when reading path $[{index}]");

    private static void AssertStructuredReadErrorFails(DbDataReader reader, Action read, string context)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            AssertOldStructuredReadFails(read, context);
            return;
        }

        var exception = Assert.Throws<SnowflakeDataConversionException>(read);
        Assert.Equal(StructuredTypeRead, exception.ErrorCode);
        Assert.Null(exception.SqlState);
        Assert.Null(exception.InnerException);
        Assert.Equal(
            $"Error: Failed to read structured type {context}. SqlState: , VendorCode: 270061, QueryId: {Assert.IsType<SnowflakeDbDataReader>(reader).GetQueryId()}",
            exception.Message);
    }

    private static void AssertExponentElementFailsAsDecimal(DbDataReader reader, int ordinal, int index = 0) =>
        AssertFloatElementFails(reader, () => GetterMatrix.ReadArray<decimal>(reader, ordinal), index);

    private static void AssertOldStructuredReadFails(Action read, string context = "when getting an array")
    {
        var error = Assert.Throws<OldSnowflakeDbException>(read);
        Assert.Equal(StructuredTypeRead, error.ErrorCode);
        Assert.Equal($"Error: Failed to read structured type {context}. SqlState: , VendorCode: 270061, QueryId: ", error.Message);
    }

    private static void ReadTimeSpan(DbDataReader reader)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetTimeSpan(0);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);
    }

    private static void ReadStructured(
        DbDataReader reader,
        Action<OldSnowflakeDbDataReader> readOld,
        Action<SnowflakeDbDataReader> readNew)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            readOld(oldReader);
        else
            readNew(Assert.IsType<SnowflakeDbDataReader>(reader));
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class VectorGetterMatrixTest : VectorGetterMatrixTestBase
{
    public VectorGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class VectorGetterMatrixOldConversionsTest : VectorGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public VectorGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
