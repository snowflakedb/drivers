extern alias OldDriver;
using System.Data.Common;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbDataAdapter = Snowflake.Data.Client.SnowflakeDbDataAdapter;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbDataAdapter = OldDriver::Snowflake.Data.Client.SnowflakeDbDataAdapter;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public abstract class BooleanGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredTypeRead = 270062;
    private const int LargeRowCount = 1000000;
    private const string ThreeRowsSql = "SELECT column1 AS I, column2 AS FLAG FROM VALUES (1, TRUE), (2, NULL), (3, FALSE) ORDER BY I";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected BooleanGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // Old values apply on the old driver, and on the new driver while the old-conversions flag is on.
    private static bool OldValuesApply =>
        OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#boolean-get-string-true-false");

    // Given the result format lane of this run
    // When the session parameter and a BOOLEAN value's text are read
    // Then the session asks for that format, and where old values apply the text is the old text of that format
    [SnowflakeFact]
    public async Task SessionRequestsTheLaneFormatAndOldBooleanTextMatchesItAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SHOW PARAMETERS LIKE 'DOTNET_QUERY_RESULT_FORMAT' IN SESSION";
        using (var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false))
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.Equal(ResultFormatLane.IsJson ? "JSON" : "ARROW", reader.GetString(reader.GetOrdinal("value")));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }

        command.CommandText = "SELECT TRUE::BOOLEAN, FALSE::BOOLEAN";
        using var row = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await row.ReadAsync(ct).ConfigureAwait(false));
        if (OldValuesApply)
        {
            Assert.Equal(ResultFormatLane.IsJson ? "1" : "True", row.GetString(0));
            Assert.Equal(ResultFormatLane.IsJson ? "0" : "False", row.GetString(1));
        }
        else
        {
            Assert.Equal("True", row.GetString(0));
            Assert.Equal("False", row.GetString(1));
        }
    }

    // Given a BOOLEAN column named FLAG
    // When its metadata is read
    // Then the field type is bool, the Snowflake type name is BOOLEAN, and the schema table describes the column
    [SnowflakeFact]
    public async Task MetadataIsBooleanAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "TRUE::BOOLEAN AS FLAG", reader =>
        {
            Assert.Equal(1, reader.FieldCount);
            Assert.Equal("FLAG", reader.GetName(0));
            Assert.Equal(0, reader.GetOrdinal("FLAG"));
            Assert.Equal(typeof(bool), reader.GetFieldType(0));
            Assert.Equal("BOOLEAN", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("FLAG", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnOrdinal]);
            Assert.Equal(0, column[SchemaTableColumn.ColumnSize]);
            Assert.Equal(0, column[SchemaTableColumn.NumericPrecision]);
            Assert.Equal(0, column[SchemaTableColumn.NumericScale]);
            Assert.Equal(typeof(bool), column[SchemaTableColumn.DataType]);
            Assert.True(Assert.IsType<bool>(column[SchemaTableColumn.AllowDBNull]));
            Assert.Equal((int)SFDataType.BOOLEAN, Assert.IsType<int>(column[SchemaTableColumn.ProviderType]));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN expression: a literal, a cast, or TO_BOOLEAN of text or a number
    // When it is read
    // Then GetValue, the indexers, GetBoolean and GetFieldValue<bool> return the bool, and GetString its text
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    [InlineData("CAST(1 AS BOOLEAN)", true)]
    [InlineData("CAST(0 AS BOOLEAN)", false)]
    [InlineData("TO_BOOLEAN('yes')", true)]
    [InlineData("TO_BOOLEAN('no')", false)]
    [InlineData("TO_BOOLEAN('TRUE')", true)]
    [InlineData("TO_BOOLEAN('false')", false)]
    [InlineData("TO_BOOLEAN('on')", true)]
    [InlineData("TO_BOOLEAN('off')", false)]
    [InlineData("TO_BOOLEAN('t')", true)]
    [InlineData("TO_BOOLEAN('f')", false)]
    [InlineData("TO_BOOLEAN('1')", true)]
    [InlineData("TO_BOOLEAN('0')", false)]
    [InlineData("TO_BOOLEAN(5)", true)]
    [InlineData("TO_BOOLEAN(-1.5)", true)]
    [InlineData("TO_BOOLEAN(0)", false)]
    [InlineData("TO_BOOLEAN(0.0)", false)]
    [InlineData("1 < 2", true)]
    public async Task ExpressionReadsAsTheBooleanAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql + " AS FLAG", reader =>
        {
            Assert.Equal(typeof(bool), reader.GetFieldType(0));
            Assert.Equal("BOOLEAN", reader.GetDataTypeName(0));
            Assert.Equal(expected, Assert.IsType<bool>(reader.GetValue(0)));
            Assert.Equal(expected, Assert.IsType<bool>(reader[0]));
            Assert.Equal(expected, Assert.IsType<bool>(reader["FLAG"]));
            Assert.Equal(expected, reader.GetBoolean(0));
            Assert.Equal(expected, reader.GetFieldValue<bool>(0));
            Assert.Equal(Text(expected), reader.GetString(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetBoolean reads it
    // Then the value is the bool
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetBooleanIsTheBooleanAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected, reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetByte reads it
    // Then the new driver returns 1 or 0 in every mode, and the old driver's Arrow result throws InvalidCastException
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetByteIsOneOrZeroUnlessTheOldDriverArrowThrowsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertGetByte(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetInt16 reads it
    // Then the value is 1 or 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetInt16IsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? (short)1 : (short)0, reader.GetInt16(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetInt32 reads it
    // Then the value is 1 or 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetInt32IsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? 1 : 0, reader.GetInt32(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetInt64 reads it
    // Then the value is 1 or 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetInt64IsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? 1L : 0L, reader.GetInt64(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetDecimal reads it
    // Then the value is 1 or 0 with scale 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetDecimalIsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? 1m : 0m, reader.GetDecimal(0));
            Assert.Equal(0, DecimalScale(reader.GetDecimal(0)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetDouble reads it
    // Then the value is 1 or 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetDoubleIsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? 1d : 0d, reader.GetDouble(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetFloat reads it
    // Then the value is 1 or 0 on both drivers
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetFloatIsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(expected ? 1f : 0f, reader.GetFloat(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetChar reads it
    // Then a JSON result with old values returns '1' or '0', the old driver's Arrow result throws InvalidCastException,
    // and the new driver otherwise throws error 270003
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetCharThrowsUnlessOldJsonReturnsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertGetChar(reader, 0, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetString and GetTextReader read it
    // Then the text is True or False, except a JSON result with old values, which is 1 or 0
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    [InlineData("CAST(1 AS BOOLEAN)", true)]
    [InlineData("CAST(0 AS BOOLEAN)", false)]
    public async Task GetStringIsTrueOrFalseUnlessOldJsonReturnsOneOrZeroAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            Assert.Equal(Text(expected), reader.GetString(0));
            using var text = reader.GetTextReader(0);
            Assert.Equal(Text(expected), text.ReadToEnd());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetStream reads it
    // Then the stream holds the UTF-8 bytes of the text for this mode
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetStreamHoldsTheBytesOfTheTextAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var bytes = Encoding.UTF8.GetBytes(Text(expected));
            using var stream = reader.GetStream(0);
            Assert.True(stream.CanRead);
            Assert.Equal(bytes.LongLength, stream.Length);
            var read = new List<byte>();
            int next;
            while ((next = stream.ReadByte()) >= 0)
                read.Add((byte)next);
            Assert.Equal(bytes, read.ToArray());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetBytes and GetStream read it
    // Then the bytes are the UTF-8 of the text for this mode
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetBytesFollowTheStringAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(Text(expected)));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetChars reads it
    // Then the characters are the text for this mode
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetCharsFollowTheStringAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertChars(reader, 0, Text(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetBytes and GetChars copy it from every data offset into a partial buffer at buffer offset 1
    // Then each call copies the part of the text that fits and leaves the rest of the buffer untouched
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetBytesAndGetCharsCopyEveryWindowAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertCopyWindows(reader, 0, Text(expected));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetFieldValue reads it
    // Then bool, bool? and object return the value, and every other T throws InvalidCastException
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetFieldValueCastsGetValueAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertFieldValueCastsGetValue(reader, expected);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetGuid reads it
    // Then the new driver throws error 270003 and the old driver throws FormatException
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetGuidFailsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertFails(reader, () => reader.GetGuid(0), "Guid", expected, typeof(FormatException), typeof(FormatException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetDateTime reads it
    // Then the new driver and the old JSON result throw error 270003, and the old Arrow result throws InvalidCastException
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetDateTimeFailsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertFails(reader, () => reader.GetDateTime(0), "DateTime", expected, typeof(OldSnowflakeDbException), typeof(InvalidCastException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetTimeSpan reads it
    // Then both drivers throw error 270003
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN", true)]
    [InlineData("FALSE::BOOLEAN", false)]
    public async Task GetTimeSpanFailsAsync(string sql, bool expected)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertFails(reader, () => ReadTimeSpan(reader), "TimeSpan", expected, typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetArray reads it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN")]
    [InlineData("FALSE::BOOLEAN")]
    [InlineData("NULL::BOOLEAN")]
    public async Task GetArrayFailsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertStructuredReadFails(
                () => ReadStructured(reader, static oldReader => oldReader.GetArray<int>(0), static newReader => newReader.GetArray<int>(0)),
                "when getting an array",
                "Method GetArray<System.Int32> can be used only for structured array or vector types");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetMap reads it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN")]
    [InlineData("FALSE::BOOLEAN")]
    [InlineData("NULL::BOOLEAN")]
    public async Task GetMapFailsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertStructuredReadFails(
                () => ReadStructured(reader, static oldReader => oldReader.GetMap<string, int>(0), static newReader => newReader.GetMap<string, int>(0)),
                "when getting a map",
                "Method GetMap<System.String, System.Int32> can be used only for structured map");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a BOOLEAN value
    // When GetObject reads it
    // Then both drivers throw error 270062
    [SnowflakeTheory]
    [InlineData("TRUE::BOOLEAN")]
    [InlineData("FALSE::BOOLEAN")]
    [InlineData("NULL::BOOLEAN")]
    public async Task GetObjectFailsAsync(string sql)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            AssertStructuredReadFails(
                () => ReadStructured(reader, static oldReader => oldReader.GetObject<object>(0), static newReader => newReader.GetObject<object>(0)),
                "when getting an object",
                "Method GetObject<System.Object> can be used only for structured object");
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL BOOLEAN value
    // When every getter reads it
    // Then IsDBNull is true, GetValue and the indexers are DBNull, GetString is null, GetTextReader is empty,
    // and every typed and copy getter fails or copies nothing as this mode defines
    [SnowflakeFact]
    public async Task NullValueIsDbNullAndEveryTypedGetterFailsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::BOOLEAN AS FLAG", reader =>
        {
            Assert.Equal(typeof(bool), reader.GetFieldType(0));
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Same(DBNull.Value, reader[0]);
            Assert.Same(DBNull.Value, reader["FLAG"]);
            Assert.Null(reader.GetString(0));
            using (var text = reader.GetTextReader(0))
                Assert.Equal(string.Empty, text.ReadToEnd());
            AssertFieldValueCastsGetValue(reader, null);

            AssertFails(reader, () => reader.GetBoolean(0), "Boolean", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetByte(0), "Byte", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetInt16(0), "Int16", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetInt32(0), "Int32", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetInt64(0), "Int64", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetDecimal(0), "Decimal", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetDouble(0), "Double", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetFloat(0), "Single", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetDateTime(0), "DateTime", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => ReadTimeSpan(reader), "TimeSpan", null, typeof(InvalidCastException), typeof(InvalidCastException));
            AssertFails(reader, () => reader.GetGuid(0), "Guid", null, typeof(InvalidCastException), typeof(ArgumentNullException));

            AssertNullCopies(reader);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a row of BOOLEAN, NULL BOOLEAN and BOOLEAN columns
    // When GetValues copies it into arrays of three, five and two slots
    // Then the slots hold the values in column order, and slots past the row are untouched
    [SnowflakeFact]
    public async Task GetValuesCopiesTheRowAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "TRUE::BOOLEAN AS T, NULL::BOOLEAN AS N, FALSE::BOOLEAN AS F", reader =>
        {
            var exact = new object[3];
            Assert.Equal(3, reader.GetValues(exact));
            Assert.Equal(new object[] { true, DBNull.Value, false }, exact);

            var wide = new object[] { "a", "b", "c", "d", "e" };
            Assert.Equal(3, reader.GetValues(wide));
            Assert.Equal(new object[] { true, DBNull.Value, false, "d", "e" }, wide);

            var narrow = new object[2];
            Assert.Equal(2, reader.GetValues(narrow));
            Assert.Equal(new object[] { true, DBNull.Value }, narrow);

            Assert.True(Assert.IsType<bool>(reader["T"]));
            Assert.Same(DBNull.Value, reader["N"]);
            Assert.False(Assert.IsType<bool>(reader[2]));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a row that mixes BOOLEAN with NUMBER and TEXT columns
    // When each column is read
    // Then each BOOLEAN column reads its own value and text, and the other columns keep their own types
    [SnowflakeFact]
    public async Task MixedRowReadsEachColumnAsync()
    {
        const string SelectList = "TRUE::BOOLEAN AS B1, 42 AS N, 'abc' AS S, NULL::BOOLEAN AS B2, FALSE::BOOLEAN AS B3";
        await GetterMatrix.OnRowAsync(_fixture, _output, SelectList, reader =>
        {
            Assert.Equal(
                new[] { typeof(bool), typeof(long), typeof(string), typeof(bool), typeof(bool) },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetFieldType).ToArray());
            Assert.Equal(
                new[] { "BOOLEAN", "FIXED", "TEXT", "BOOLEAN", "BOOLEAN" },
                Enumerable.Range(0, reader.FieldCount).Select(reader.GetDataTypeName).ToArray());

            var values = new object[5];
            Assert.Equal(5, reader.GetValues(values));
            Assert.Equal(new object[] { true, 42L, "abc", DBNull.Value, false }, values);

            Assert.Equal(Text(true), reader.GetString(0));
            Assert.Equal("abc", reader.GetString(2));
            Assert.Equal(Text(false), reader.GetString(4));
            Assert.Null(reader.GetString(3));
            Assert.Equal(42L, reader.GetInt64(1));
            GetterMatrix.AssertBytes(reader, 4, Encoding.UTF8.GetBytes(Text(false)));
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(Text(true)));
            Assert.Equal(1, reader.GetInt32(0));
            Assert.Equal(0, reader.GetInt32(4));
            Assert.True(reader.IsDBNull(3));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given rows TRUE, NULL and FALSE
    // When they are read with ReadAsync, IsDBNullAsync and GetFieldValueAsync
    // Then the async reads return what the sync reads return, and GetFieldValueAsync<string> throws InvalidCastException
    [SnowflakeFact]
    public async Task AsyncReadsReturnTheBooleanAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT column1 AS I, column2 AS FLAG FROM VALUES (1, TRUE), (2, NULL), (3, FALSE) ORDER BY I";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.False(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
        Assert.True(await reader.GetFieldValueAsync<bool>(1, ct).ConfigureAwait(false));
        Assert.True(Assert.IsType<bool>(await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false)));
        await Assert.ThrowsAsync<InvalidCastException>(() => reader.GetFieldValueAsync<string>(1, ct)).ConfigureAwait(false);
        Assert.Equal(Text(true), reader.GetString(1));

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.True(await reader.IsDBNullAsync(1, ct).ConfigureAwait(false));
        Assert.Same(DBNull.Value, await reader.GetFieldValueAsync<object>(1, ct).ConfigureAwait(false));
        await Assert.ThrowsAsync<InvalidCastException>(() => reader.GetFieldValueAsync<bool>(1, ct)).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.False(await reader.GetFieldValueAsync<bool>(1, ct).ConfigureAwait(false));
        Assert.Equal(Text(false), reader.GetString(1));

        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    // Given a query whose first value is a BOOLEAN or a NULL BOOLEAN
    // When ExecuteScalar and ExecuteScalarAsync run it
    // Then they return the bool, or DBNull for NULL
    [SnowflakeTheory]
    [InlineData("SELECT TRUE::BOOLEAN, 7", true)]
    [InlineData("SELECT FALSE::BOOLEAN", false)]
    [InlineData("SELECT NULL::BOOLEAN", null)]
    public async Task ExecuteScalarReturnsTheBooleanAsync(string sql, bool? expected)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = sql;

        var scalar = command.ExecuteScalar();
        var scalarAsync = await command.ExecuteScalarAsync(ct).ConfigureAwait(false);

        if (expected is { } value)
        {
            Assert.Equal(value, Assert.IsType<bool>(scalar));
            Assert.Equal(value, Assert.IsType<bool>(scalarAsync));
        }
        else
        {
            Assert.Same(DBNull.Value, scalar);
            Assert.Same(DBNull.Value, scalarAsync);
        }
    }

    // Given rows TRUE, NULL and FALSE
    // When DataTable.Load reads them into a new table
    // Then the BOOLEAN column is typed bool and holds the values
    [SnowflakeFact]
    public async Task DataTableLoadTypesTheColumnAsBoolAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = ThreeRowsSql;
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        var table = new DataTable();
        table.Load(reader);

        Assert.Equal(typeof(bool), Assert.IsType<DataColumn>(table.Columns["FLAG"]).DataType);
        Assert.Equal(new object[] { true, DBNull.Value, false }, table.Rows.Cast<DataRow>().Select(static row => row["FLAG"]).ToArray());
    }

    // Given rows TRUE, NULL and FALSE
    // When a data adapter fills a new table and a table whose FLAG columns are typed bool, string and int
    // Then the new table's column is bool, and each typed column holds the bool converted to its type
    [SnowflakeFact]
    public async Task DataAdapterFillTypesTheColumnAsBoolAndConvertsIntoTypedColumnsAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();

        command.CommandText = ThreeRowsSql;
        using (var adapter = CreateAdapter(command))
        {
            var untyped = new DataTable();
            Assert.Equal(3, adapter.Fill(untyped));
            Assert.Equal(typeof(bool), Assert.IsType<DataColumn>(untyped.Columns["FLAG"]).DataType);
            Assert.Equal(new object[] { true, DBNull.Value, false }, untyped.Rows.Cast<DataRow>().Select(static row => row["FLAG"]).ToArray());
        }

        command.CommandText = "SELECT column1 AS I, column2 AS FLAG, column2 AS FLAG_TEXT, column2 AS FLAG_NUMBER "
            + "FROM VALUES (1, TRUE), (2, NULL), (3, FALSE) ORDER BY I";
        using (var adapter = CreateAdapter(command))
        {
            var typed = new DataTable();
            typed.Columns.Add("I", typeof(long));
            typed.Columns.Add("FLAG", typeof(bool));
            typed.Columns.Add("FLAG_TEXT", typeof(string));
            typed.Columns.Add("FLAG_NUMBER", typeof(int));
            Assert.Equal(3, adapter.Fill(typed));

            var rows = typed.Rows.Cast<DataRow>().ToArray();
            Assert.Equal(new object[] { true, DBNull.Value, false }, rows.Select(static row => row["FLAG"]).ToArray());
            Assert.Equal(new object[] { "True", DBNull.Value, "False" }, rows.Select(static row => row["FLAG_TEXT"]).ToArray());
            Assert.Equal(new object[] { 1, DBNull.Value, 0 }, rows.Select(static row => row["FLAG_NUMBER"]).ToArray());
        }
    }

    // Given a temporary table with BOOLEAN values TRUE, FALSE and NULL
    // When each row is read with every getter
    // Then each getter reads the table value as it reads a literal
    [SnowflakeFact]
    public async Task TableColumnReadsAsTheLiteralDoesAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var tableName = $"UD_BOOL_MATRIX_{Guid.NewGuid():N}";
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        try
        {
            command.CommandText = $"CREATE TEMPORARY TABLE {tableName} (I INT, FLAG BOOLEAN)";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            command.CommandText = $"INSERT INTO {tableName} (I, FLAG) VALUES (1, TRUE), (2, FALSE), (3, NULL)";
            Assert.Equal(3, await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false));

            command.CommandText = $"SELECT I, FLAG FROM {tableName} ORDER BY I";
            using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.Equal(typeof(bool), reader.GetFieldType(1));
            Assert.Equal("BOOLEAN", reader.GetDataTypeName(1));

            foreach (var expected in new[] { true, false })
            {
                Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
                AssertNonNullRow(reader, 1, expected);
            }

            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            Assert.True(reader.IsDBNull(1));
            Assert.Same(DBNull.Value, reader.GetValue(1));
            Assert.Null(reader.GetString(1));
            AssertFails(reader, () => reader.GetBoolean(1), "Boolean", null, typeof(InvalidCastException), typeof(InvalidCastException));
            Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            command.CommandText = $"DROP TABLE IF EXISTS {tableName}";
            await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    // Given BOOLEAN parameters bound with DbType.Boolean
    // When SELECT ?::BOOLEAN reads them back
    // Then each getter reads the bound value as it reads a literal
    [SnowflakeTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task BoundParameterReadsAsTheLiteralDoesAsync(bool value)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT ?::BOOLEAN AS FLAG, ?::BOOLEAN AS MISSING";
        AddBooleanParameter(command, "1", value);
        AddBooleanParameter(command, "2", DBNull.Value);
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal("BOOLEAN", reader.GetDataTypeName(0));
        AssertNonNullRow(reader, 0, value);
        Assert.True(reader.IsDBNull(1));
        Assert.Same(DBNull.Value, reader.GetValue(1));
        Assert.Null(reader.GetString(1));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    // Given 1,000,000 rows whose BOOLEAN is whether the row id is even
    // When every row is read
    // Then every chunk reads the value, its text and its number, and half of the rows are true
    [SnowflakeFact]
    public async Task EveryRowOfAMultiChunkResultReadsItsValueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT id, (id % 2 = 0)::BOOLEAN AS FLAG "
            + $"FROM (SELECT seq8() AS id FROM TABLE(GENERATOR(ROWCOUNT => {LargeRowCount})))";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);

        var readsByte = !BehaviorDifference.OldDriverOnly("BD#reader-conversions-work-for-both-result-formats") || ResultFormatLane.IsJson;
        var trueText = Text(true);
        var falseText = Text(false);
        var rows = 0;
        var trues = 0;
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            var expected = reader.GetInt64(0) % 2 == 0;
            Assert.Equal(expected, reader.GetBoolean(1));
            Assert.Equal(expected, (bool)reader.GetValue(1));
            Assert.Equal(expected ? trueText : falseText, reader.GetString(1));
            Assert.Equal(expected ? 1 : 0, readsByte ? reader.GetByte(1) : reader.GetInt32(1));
            rows++;
            if (expected)
                trues++;
        }

        Assert.Equal(LargeRowCount, rows);
        Assert.Equal(LargeRowCount / 2, trues);
    }

    private static string Text(bool value) =>
        OldValuesApply && ResultFormatLane.IsJson
            ? value ? "1" : "0"
            : value ? "True" : "False";

    private async Task<ISnowflakeDbConnection> OpenAsync(CancellationToken cancellationToken)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    private static void AssertNonNullRow(DbDataReader reader, int ordinal, bool expected)
    {
        Assert.False(reader.IsDBNull(ordinal));
        Assert.Equal(expected, Assert.IsType<bool>(reader.GetValue(ordinal)));
        Assert.Equal(expected, reader.GetBoolean(ordinal));
        Assert.Equal(expected ? 1 : 0, reader.GetInt32(ordinal));
        Assert.Equal(expected ? 1L : 0L, reader.GetInt64(ordinal));
        Assert.Equal(expected ? 1m : 0m, reader.GetDecimal(ordinal));
        Assert.Equal(Text(expected), reader.GetString(ordinal));
        AssertGetByte(reader, ordinal, expected);
        AssertGetChar(reader, ordinal, expected);
        GetterMatrix.AssertChars(reader, ordinal, Text(expected));
    }

    private static void AssertGetByte(DbDataReader reader, int ordinal, bool expected)
    {
        if (BehaviorDifference.OldDriverOnly("BD#reader-conversions-work-for-both-result-formats") && !ResultFormatLane.IsJson)
            Assert.Throws<InvalidCastException>(() => reader.GetByte(ordinal));
        else
            Assert.Equal(expected ? (byte)1 : (byte)0, reader.GetByte(ordinal));
    }

    private static void AssertGetChar(DbDataReader reader, int ordinal, bool expected)
    {
        if (ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#boolean-get-char-throws")))
            Assert.Equal(expected ? '1' : '0', reader.GetChar(ordinal));
        else if (BehaviorDifference.OldDriverOnly("BD#boolean-get-char-throws"))
            Assert.Throws<InvalidCastException>(() => reader.GetChar(ordinal));
        else
            AssertConversionError(reader, () => reader.GetChar(ordinal), "Char", isNull: false);
    }

    private static void AssertNullCopies(DbDataReader reader)
    {
        if (BehaviorDifference.OldDriverOnly("BD#reader-copy-getters-on-null-throw"))
        {
            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<NullReferenceException>(() => reader.GetChar(0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, new byte[1], 0, 1));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, new char[1], 0, 1));
                Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
                return;
            }

            Assert.Throws<InvalidCastException>(() => reader.GetChar(0));
            AssertArrowNullCopiesNothing(reader);
            return;
        }

        AssertConversionError(reader, () => reader.GetChar(0), "Char", isNull: true);
        if (OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson)
        {
            AssertArrowNullCopiesNothing(reader);
            return;
        }

        AssertConversionError(reader, () => reader.GetBytes(0, 0, null, 0, 0), "Byte[]", isNull: true);
        AssertConversionError(reader, () => reader.GetChars(0, 0, null, 0, 0), "Char[]", isNull: true);
        AssertConversionError(reader, () => reader.GetBytes(0, 0, new byte[1], 0, 1), "Byte[]", isNull: true);
        AssertConversionError(reader, () => reader.GetChars(0, 0, new char[1], 0, 1), "Char[]", isNull: true);
        AssertConversionError(reader, () => reader.GetStream(0), "Byte[]", isNull: true);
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
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => reader.GetBytes(0, 1, new byte[1], 0, 1)).ParamName);
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => reader.GetChars(0, 1, new char[1], 0, 1)).ParamName);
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

    // GetFieldValue<T> is DbDataReader's cast of GetValue on both drivers, so a BOOLEAN read as string throws
    // InvalidCastException although GetString returns its text.
    private static void AssertFieldValueCastsGetValue(DbDataReader reader, bool? expected)
    {
        if (expected is { } value)
        {
            Assert.Equal(value, reader.GetFieldValue<bool>(0));
            Assert.Equal(value, reader.GetFieldValue<bool?>(0));
            Assert.Equal(value, Assert.IsType<bool>(reader.GetFieldValue<object>(0)));
        }
        else
        {
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<bool?>(0));
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
        }

        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<short>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<int>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<long>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<decimal>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<double>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<float>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<char>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTime>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<DateTimeOffset>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<TimeSpan>(0));
        Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<byte[]>(0));
    }

    private static void AssertFails(DbDataReader reader, Action read, string target, bool? value, Type oldJson, Type oldArrow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            AssertConversionError(reader, read, target, isNull: value is null);
            return;
        }

        var expected = ResultFormatLane.IsJson ? oldJson : oldArrow;
        if (expected != typeof(OldSnowflakeDbException))
        {
            Assert.Throws(expected, read);
            return;
        }

        var error = Assert.Throws<OldSnowflakeDbException>(read);
        Assert.Equal(InvalidDataConversion, error.ErrorCode);
        Assert.Null(error.SqlState);
        var oldText = value is not { } present ? string.Empty : Text(present);
        Assert.Equal(
            $"Error: Failed to convert data {oldText} from type BOOLEAN to type System.{target}. SqlState: , VendorCode: 270003, QueryId: ",
            error.Message);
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
            $"Error: Failed to convert data {(isNull ? "NULL" : "[value hidden]")} from type BOOLEAN to type {target}. SqlState: , VendorCode: 270003, QueryId: {queryId}",
            error.Message);
    }

    private static void AssertStructuredReadFails(Action read, string context, string detail)
    {
        var expectedMessage = $"Error: Failed to read structured type {context}. \\n : Error : {detail} SqlState: , VendorCode: 270062, QueryId: ";
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var error = Assert.Throws<OldSnowflakeDbException>(read);
            Assert.Equal(StructuredTypeRead, error.ErrorCode);
            Assert.Equal(expectedMessage, error.Message);
            return;
        }

        var exception = Assert.Throws<SnowflakeDataConversionException>(read);
        Assert.Equal(StructuredTypeRead, exception.ErrorCode);
        Assert.Null(exception.SqlState);
        Assert.Null(exception.InnerException);
        Assert.Equal(expectedMessage, exception.Message);
    }

    private static void AddBooleanParameter(DbCommand command, string name, object value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = DbType.Boolean;
        parameter.Value = value;
        command.Parameters.Add(parameter);
    }

    private static DbDataAdapter CreateAdapter(DbCommand selectCommand)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            return new OldSnowflakeDbDataAdapter((OldSnowflakeDbCommand)selectCommand);
        return new NewSnowflakeDbDataAdapter((NewSnowflakeDbCommand)selectCommand);
    }

    private static int DecimalScale(decimal value) => (decimal.GetBits(value)[3] >> 16) & 0xFF;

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
public sealed class BooleanGetterMatrixTest : BooleanGetterMatrixTestBase
{
    public BooleanGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BooleanGetterMatrixOldConversionsTest : BooleanGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public BooleanGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
