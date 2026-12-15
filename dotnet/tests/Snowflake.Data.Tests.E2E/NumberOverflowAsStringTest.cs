extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using Snowflake.Data.Client;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbDataAdapter = Snowflake.Data.Client.SnowflakeDbDataAdapter;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbDataAdapter = OldDriver::Snowflake.Data.Client.SnowflakeDbDataAdapter;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// The ALLOW_NUMBER_OVERFLOW_AS_STRING connection option for FIXED columns. The result format is the
/// <c>QUERY_RESULT_FORMAT</c> lane. The old-conversions flag, and the old driver, follow the result shape.
/// </summary>
public abstract class NumberOverflowAsStringTestBase : LiveE2ETestBase
{
    private const int InvalidDataConversion = 270003;
    private const int InternalError = 270001;
    private const int InvalidConnectionString = 270008;
    private const string FlagOn = "ALLOW_NUMBER_OVERFLOW_AS_STRING=true";
    private const string FlagOff = "ALLOW_NUMBER_OVERFLOW_AS_STRING=false";
    private const string BigNumber = "99999999999999999999999999999999";
    private const string BigNegativeNumber = "-99999999999999999999999999999999";
    private const string BigNonIntNumber = "9999999999999999999999999999999.9";
    private const string InsideDecimalOutsideLong = "99999999999999999999";
    private const string DecimalMax = "79228162514264337593543950335";
    private const string BeyondDecimalMax = "79228162514264337593543950336";
    private const int ChunkedRows = 500_000;

    protected NumberOverflowAsStringTestBase(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    private static bool OnOldDriver => TestDriver.Current == TestDriver.Kind.Old;

    private static bool OldValues => OnOldDriver || OldConversionsFlag.IsEnabled;

    private static bool OldJson => OldValues && ResultFormatLane.IsJson;

    private static bool OldArrow => OldValues && !ResultFormatLane.IsJson;

    [SnowflakeFact]
    public async Task ShouldRunInTheResultFormatOfTheLaneAsync()
    {
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'DOTNET_QUERY_RESULT_FORMAT' IN SESSION";
        using var reader = await cmd.ExecuteReaderAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(TestContext.Current.CancellationToken).ConfigureAwait(false));
        Assert.Equal(ResultFormatLane.IsJson ? "JSON" : "ARROW", reader.GetString(reader.GetOrdinal("value")));
    }

    [SnowflakeFact]
    public async Task ShouldReturnStringFromEveryReaderPathForOverflowWhenFlagIsSetAsync()
    {
        const string SelectList = $"'{BigNumber}'::NUMBER(38,0) AS COLA, '{BigNegativeNumber}'::NUMBER(38,0) AS COLB, '{BigNonIntNumber}'::NUMBER(37,1) AS COLC";
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT " + SelectList;

        Assert.Equal(BigNumber, Assert.IsType<string>(cmd.ExecuteScalar()));
        Assert.Equal(BigNumber, Assert.IsType<string>(await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false)));

        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetValue(0)));
        Assert.Equal(BigNegativeNumber, Assert.IsType<string>(reader.GetValue(1)));
        Assert.Equal(BigNonIntNumber, Assert.IsType<string>(reader.GetValue(2)));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader[0]));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader["COLA"]));
        Assert.Equal(BigNonIntNumber, Assert.IsType<string>(reader["COLC"]));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetFieldValue<object>(0)));
        Assert.Equal(BigNumber, reader.GetString(0));
        Assert.Equal(BigNegativeNumber, reader.GetString(1));
        Assert.Equal(BigNonIntNumber, reader.GetString(2));

        var values = new object[3];
        Assert.Equal(3, reader.GetValues(values));
        Assert.Equal(BigNumber, Assert.IsType<string>(values[0]));
        Assert.Equal(BigNegativeNumber, Assert.IsType<string>(values[1]));
        Assert.Equal(BigNonIntNumber, Assert.IsType<string>(values[2]));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldReportTheNumberFieldTypeWhileGetValueReturnsAStringAsync()
    {
        await OnRowAsync(FlagOn, $"'{BigNumber}'::NUMBER(38,0) AS COLA, '{BigNonIntNumber}'::NUMBER(37,1) AS COLC", reader =>
        {
            Assert.Equal(typeof(long), reader.GetFieldType(0));
            Assert.Equal(typeof(decimal), reader.GetFieldType(1));
            Assert.Equal("FIXED", reader.GetDataTypeName(0));
            Assert.Equal("FIXED", reader.GetDataTypeName(1));
            Assert.IsType<string>(reader.GetValue(0));
            Assert.IsType<string>(reader.GetValue(1));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldStoreOverflowAsStringOnlyInAStringColumnAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"SELECT '{BigNumber}'::NUMBER(38,0) AS COLA";

        var preTyped = new DataTable();
        preTyped.Columns.Add("COLA", typeof(string));
        using (var adapter = CreateAdapter(cmd))
            Assert.Equal(1, adapter.Fill(preTyped));
        Assert.Equal(BigNumber, Assert.IsType<string>(preTyped.Rows[0]["COLA"]));

        using (var adapter = CreateAdapter(cmd))
            AssertCannotStoreInInt64Column(() => adapter.Fill(new DataTable()));

        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        AssertCannotStoreInInt64Column(() => new DataTable().Load(reader));
    }

    [SnowflakeFact]
    public async Task ShouldThrowFromEveryOtherGetterOfAnOverflowValueAsBeforeWhenFlagIsSetAsync()
    {
        await OnRowAsync(FlagOn, $"'{BigNumber}'::NUMBER(38,0)", reader =>
        {
            Assert.Equal(BigNumber, reader.GetString(0));

            if (OldArrow && BehaviorDifference.OldDriverOnly("BD#reader-conversions-work-for-both-result-formats"))
            {
                Assert.Throws<OverflowException>(() => reader.GetDouble(0));
                Assert.Throws<OverflowException>(() => reader.GetFloat(0));
                Assert.Throws<OverflowException>(() => reader.GetBoolean(0));
                Assert.Throws<OverflowException>(() => reader.GetChar(0));
            }
            else
            {
                Assert.Equal(1e32, reader.GetDouble(0));
                Assert.Equal(1e32f, reader.GetFloat(0));
                Assert.Equal(!OldJson, reader.GetBoolean(0));
                if (OldJson)
                    Assert.Equal('9', reader.GetChar(0));
                else
                    AssertConversionFails(() => reader.GetChar(0), typeof(char), overflowCause: false, oldJson: null, oldArrow: typeof(OverflowException));
            }

            var integerFailure = OldJson ? typeof(InvalidCastException) : typeof(OverflowException);
            AssertConversionFails(() => reader.GetInt64(0), typeof(long), overflowCause: false, integerFailure, typeof(OverflowException));
            AssertConversionFails(() => reader.GetInt32(0), typeof(int), overflowCause: false, integerFailure, typeof(OverflowException));
            AssertConversionFails(() => reader.GetInt16(0), typeof(short), overflowCause: false, integerFailure, typeof(OverflowException));
            AssertConversionFails(() => reader.GetDecimal(0), typeof(decimal), overflowCause: true, typeof(InvalidCastException), typeof(OverflowException));
        }).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(BigNumber, 38, 0)]
    [InlineData(BigNonIntNumber, 37, 1)]
    public async Task ShouldThrowOverflowFromGetValueWhenFlagIsNotSetAsync(string literal, int precision, int scale)
    {
        await OnRowAsync(null, $"'{literal}'::NUMBER({precision},{scale})", reader =>
        {
            AssertConversionFails(() => reader.GetValue(0), typeof(object), overflowCause: true, typeof(OverflowException), typeof(OverflowException));
            AssertConversionFails(() => reader.GetFieldValue<object>(0), typeof(object), overflowCause: true, typeof(OverflowException), typeof(OverflowException));
            AssertConversionFails(() => reader.GetDecimal(0), typeof(decimal), overflowCause: true, typeof(OverflowException), typeof(OverflowException));
            Assert.Equal(literal, reader.GetString(0));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldThrowOverflowFromDataAdapterFillWhenFlagIsNotSetAsync()
    {
        using var conn = await OpenConnectionAsync(null).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"SELECT '{BigNumber}'::NUMBER(38,0) AS COLA";
        using var adapter = CreateAdapter(cmd);
        AssertConversionFails(() => adapter.Fill(new DataTable()), typeof(object), overflowCause: true, typeof(OverflowException), typeof(OverflowException));
    }

    [SnowflakeFact]
    public async Task ShouldKeepTheNumberTypeOfValuesInsideDecimalWhenFlagIsSetAsync()
    {
        await OnRowAsync(FlagOn, "123.45::NUMBER(10,2), 42::NUMBER(38,0), -42::NUMBER(38,0)", reader =>
        {
            AssertDecimal(123.45m, 2, reader.GetValue(0));
            Assert.Equal(42L, Assert.IsType<long>(reader.GetValue(1)));
            Assert.Equal(-42L, Assert.IsType<long>(reader.GetValue(2)));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReturnTheOldDriverTypeForAScaleZeroValueBetweenLongAndDecimalWhenFlagIsSetAsync()
    {
        await OnRowAsync(FlagOn, $"'{InsideDecimalOutsideLong}'::NUMBER(38,0)", reader =>
        {
            if (OldJson)
                Assert.Equal(InsideDecimalOutsideLong, Assert.IsType<string>(reader.GetValue(0)));
            else
                AssertDecimal(decimal.Parse(InsideDecimalOutsideLong, CultureInfo.InvariantCulture), 0, reader.GetValue(0));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReadTheEdgesOfTheDecimalRangeWhenFlagIsSetAsync()
    {
        const string SelectList =
            $"'{DecimalMax}'::NUMBER(38,0), '-{DecimalMax}'::NUMBER(38,0), '{BeyondDecimalMax}'::NUMBER(38,0), '-{BeyondDecimalMax}'::NUMBER(38,0), "
            + $"'{DecimalMax}.0'::NUMBER(38,1), '-{DecimalMax}.0'::NUMBER(38,1), '{BeyondDecimalMax}.0'::NUMBER(38,1), '-{BeyondDecimalMax}.0'::NUMBER(38,1), "
            + $"'7922816251426433759354395033.5'::NUMBER(38,1), '{DecimalMax}.5'::NUMBER(38,1), '{DecimalMax}.4'::NUMBER(38,1)";
        await OnRowAsync(FlagOn, SelectList, reader =>
        {
            if (OldJson)
            {
                Assert.Equal(DecimalMax, Assert.IsType<string>(reader.GetValue(0)));
                Assert.Equal("-" + DecimalMax, Assert.IsType<string>(reader.GetValue(1)));
            }
            else
            {
                AssertDecimal(decimal.MaxValue, 0, reader.GetValue(0));
                AssertDecimal(decimal.MinValue, 0, reader.GetValue(1));
            }

            Assert.Equal(BeyondDecimalMax, Assert.IsType<string>(reader.GetValue(2)));
            Assert.Equal("-" + BeyondDecimalMax, Assert.IsType<string>(reader.GetValue(3)));
            AssertDecimal(decimal.MaxValue, 0, reader.GetValue(4));
            AssertDecimal(decimal.MinValue, 0, reader.GetValue(5));
            Assert.Equal(BeyondDecimalMax + ".0", Assert.IsType<string>(reader.GetValue(6)));
            Assert.Equal("-" + BeyondDecimalMax + ".0", Assert.IsType<string>(reader.GetValue(7)));
            AssertDecimal(7922816251426433759354395033.5m, 1, reader.GetValue(8));
            Assert.Equal(DecimalMax + ".5", Assert.IsType<string>(reader.GetValue(9)));
            AssertDecimal(decimal.MaxValue, 0, reader.GetValue(10));

            Assert.Equal(decimal.MaxValue, reader.GetDecimal(0));
            Assert.Equal(decimal.MaxValue, reader.GetDecimal(4));
            AssertConversionFails(() => reader.GetDecimal(2), typeof(decimal), overflowCause: true, typeof(InvalidCastException), typeof(OverflowException));
            AssertConversionFails(() => reader.GetDecimal(6), typeof(decimal), overflowCause: true, typeof(InvalidCastException), typeof(OverflowException));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReadAScaleAboveTwentyEightAsADecimalWhenFlagIsSetAsync()
    {
        const string SelectList =
            "1::NUMBER(38,30), -0.500000000000000000000000000060::NUMBER(38,30), 1::NUMBER(38,37), "
            + "-9.9999999999999999999999999999999999999::NUMBER(38,37), 0.0000000000000000000000000000001::NUMBER(38,37)";
        await OnRowAsync(FlagOn, SelectList, reader =>
        {
            decimal Expected(string digits, int scale, decimal nearest) =>
                OldArrow ? GetterMatrix.ArrowDecimal(digits, scale) : nearest;

            AssertDecimal(Expected("-0.500000000000000000000000000060", 30, -0.5000000000000000000000000001m), reader.GetValue(1));
            AssertDecimal(Expected("-9." + new string('9', 37), 37, -10.000000000000000000000000000m), reader.GetValue(3));

            if (OldJson && BehaviorDifference.OldDriverOnly("BD#fixed-get-decimal-nearest"))
            {
                Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetValue(0));
                Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetValue(2));
                Assert.Throws<ArgumentOutOfRangeException>(() => reader.GetValue(4));
                return;
            }

            AssertDecimal(Expected("1." + new string('0', 30), 30, 1.0000000000000000000000000000m), reader.GetValue(0));
            AssertDecimal(Expected("1." + new string('0', 37), 37, 1.0000000000000000000000000000m), reader.GetValue(2));
            if (OldArrow && BehaviorDifference.OldDriverOnly("BD#fixed-get-decimal-nearest"))
                Assert.Throws<InvalidCastException>(() => reader.GetValue(4));
            else
                AssertDecimal(0.0000000000000000000000000000m, reader.GetValue(4));
        }).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldReadNullAsDbNullWhenFlagIsSetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT NULL::NUMBER(38,0), NULL::NUMBER(38,30)";

        Assert.Same(DBNull.Value, cmd.ExecuteScalar());
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        for (var ordinal = 0; ordinal < 2; ordinal++)
        {
            Assert.True(reader.IsDBNull(ordinal));
            Assert.Same(DBNull.Value, reader.GetValue(ordinal));
            Assert.Same(DBNull.Value, reader[ordinal]);
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(ordinal));
        }

        var values = new object[2];
        Assert.Equal(2, reader.GetValues(values));
        Assert.Equal(new object[] { DBNull.Value, DBNull.Value }, values);
    }

    [SnowflakeFact]
    public async Task ShouldReadOverflowInALaterChunkAsStringWhenFlagIsSetAsync()
    {
        Skip.When(
            TestDriver.Current == TestDriver.Kind.New && ResultFormatLane.IsJson,
            "sf_core builds each JSON chunk with its own FIXED width, and a Decimal128 chunk after an Int64 chunk is read with the Int64 stream schema");
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText =
            $"SELECT IFF(n = {ChunkedRows}, '{BigNumber}'::NUMBER(38,0), n) AS c FROM "
            + $"(SELECT ROW_NUMBER() OVER (ORDER BY SEQ8())::NUMBER(38,0) AS n FROM TABLE(GENERATOR(ROWCOUNT => {ChunkedRows}))) ORDER BY n";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // The server sends every batch of this column as Decimal128 today, so the old Arrow value of every
        // smaller row is a decimal.
        for (var row = 1; row < ChunkedRows; row++)
        {
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            if (OldArrow)
                AssertDecimal(row, 0, reader.GetValue(0));
            else
                Assert.Equal(row, Assert.IsType<long>(reader.GetValue(0)));
        }

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetValue(0)));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    [SnowflakeFact]
    public async Task ShouldReadASmallValueByTheBatchItSharesWithAnOverflowValueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(FlagOn).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"SELECT c FROM (SELECT 42::NUMBER(38,0) AS c UNION ALL SELECT '{BigNumber}'::NUMBER(38,0)) ORDER BY c";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        if (OldArrow)
            AssertDecimal(42m, 0, reader.GetValue(0));
        else
            Assert.Equal(42L, Assert.IsType<long>(reader.GetValue(0)));
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetValue(0)));
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false));
    }

    [SnowflakeTheory]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=TRUE")]
    [InlineData("allow_Number_Overflow_As_String=True")]
    public async Task ShouldAcceptTheFlagInAnyCaseAsync(string setting)
    {
        await OnRowAsync(setting, $"'{BigNumber}'::NUMBER(38,0)", reader =>
            Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetValue(0)))).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(FlagOff)]
    [InlineData("Allow_Number_Overflow_As_String=False")]
    public async Task ShouldThrowOverflowWhenFlagIsFalseAsync(string setting)
    {
        await OnRowAsync(setting, $"'{BigNumber}'::NUMBER(38,0)", reader =>
            AssertConversionFails(() => reader.GetValue(0), typeof(object), overflowCause: true, typeof(OverflowException), typeof(OverflowException))).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public void ShouldRejectAFlagValueThatIsNotABoolean()
    {
        using var conn = Fixture.Factory.Create(Output);
        conn.ConnectionString = $"{conn.ConnectionString.TrimEnd(';')};ALLOW_NUMBER_OVERFLOW_AS_STRING=yes";

        if (BehaviorDifference.NewDriverOnly("BD#open-failure-message-not-prefixed"))
        {
            var error = Assert.Throws<SnowflakeConfigurationException>(() => conn.Open());
            Assert.Equal(InvalidConnectionString, error.ErrorCode);
            Assert.Null(error.SqlState);
            Assert.Null(error.InnerException);
            Assert.Equal(
                "Error: Connection string is invalid: Invalid value of parameter ALLOW_NUMBER_OVERFLOW_AS_STRING. SqlState: , VendorCode: 270008, QueryId: ",
                error.Message);
            return;
        }

        var oldError = Assert.Throws<OldSnowflakeDbException>(() => conn.Open());
        Assert.Equal(InternalError, oldError.ErrorCode);
        Assert.Equal("08006", oldError.SqlState);
        Assert.Equal(
            "Error: Snowflake Internal Error: Unable to connect. String 'yes' was not recognized as a valid Boolean. SqlState: 08006, VendorCode: 270001, QueryId: ",
            oldError.Message);
        Assert.IsType<FormatException>(oldError.InnerException);
    }

    [SnowflakeTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ShouldNotChangeTextValuesAsync(bool flag)
    {
        await OnRowAsync(flag ? FlagOn : FlagOff, $"'abc'::TEXT, '{BigNumber}'::TEXT", reader =>
        {
            Assert.Equal("abc", Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(BigNumber, Assert.IsType<string>(reader.GetValue(1)));
            Assert.Equal(BigNumber, reader.GetString(1));
            Assert.Equal(1e32, reader.GetDouble(1));
            var integerFailure = OldJson && flag ? typeof(InvalidCastException) : typeof(OverflowException);
            AssertConversionFails(() => reader.GetInt64(1), typeof(long), overflowCause: true, integerFailure, typeof(OverflowException), "TEXT");
        }).ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ShouldNotChangeRealAndDecfloatValuesAsync(bool flag)
    {
        Skip.FutureMilestone("REAL and DECFLOAT result getters are not implemented yet");

        await OnRowAsync(flag ? FlagOn : FlagOff, "1.5::REAL, '1e100'::DECFLOAT", reader =>
        {
            Assert.Equal(1.5, Assert.IsType<double>(reader.GetValue(0)));
            Assert.Equal(ResultFormatLane.IsJson ? "1e100" : "1E100", Assert.IsType<string>(reader.GetValue(1)));
        }).ConfigureAwait(false);
    }

    /// <summary>
    /// The new driver throws <see cref="SnowflakeDataConversionException"/> 270003, with an
    /// <see cref="OverflowException"/> cause when <paramref name="overflowCause"/> is set. The old driver throws
    /// <paramref name="oldJson"/> or <paramref name="oldArrow"/> for the lane; a null <paramref name="oldJson"/>
    /// means the JSON lane never reaches this call.
    /// </summary>
    private static void AssertConversionFails(Action read, Type target, bool overflowCause, Type? oldJson, Type oldArrow, string snowflakeType = "FIXED")
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            var error = Assert.Throws<SnowflakeDataConversionException>(read);
            Assert.Equal(InvalidDataConversion, error.ErrorCode);
            Assert.Null(error.SqlState);
            Assert.Equal(
                $"Error: Failed to convert data [value hidden] from type {snowflakeType} to type {target.Name}. SqlState: , VendorCode: 270003, QueryId: {error.QueryId}",
                error.Message);
            if (overflowCause)
                Assert.IsType<OverflowException>(error.InnerException);
            else
                Assert.Null(error.InnerException);
            return;
        }

        var expected = ResultFormatLane.IsJson ? oldJson : oldArrow;
        Assert.NotNull(expected);
        Assert.Throws(expected, read);
    }

    private static void AssertCannotStoreInInt64Column(Action fill)
    {
        var error = Assert.Throws<ArgumentException>(fill);
        Assert.Equal($"Value was either too large or too small for an Int64.Couldn't store <{BigNumber}> in COLA Column.  Expected type is Int64.", error.Message);
        Assert.IsType<OverflowException>(error.InnerException);
    }

    private static void AssertDecimal(decimal expected, object value) =>
        AssertDecimal(expected, DecimalScale(expected), value);

    private static void AssertDecimal(decimal expected, int scale, object value)
    {
        var number = Assert.IsType<decimal>(value);
        Assert.Equal(expected, number);
        Assert.Equal(scale, DecimalScale(number));
    }

    private static int DecimalScale(decimal value) => (decimal.GetBits(value)[3] >> 16) & 0xFF;

    private static DbDataAdapter CreateAdapter(DbCommand selectCommand)
    {
        if (OnOldDriver)
            return new OldSnowflakeDbDataAdapter((OldSnowflakeDbCommand)selectCommand);
        return new NewSnowflakeDbDataAdapter((NewSnowflakeDbCommand)selectCommand);
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(string? setting, CancellationToken ct = default)
    {
        if (ct == CancellationToken.None)
            ct = TestContext.Current.CancellationToken;

        var conn = Fixture.Factory.Create(Output);
        if (setting is not null)
            conn.ConnectionString = $"{conn.ConnectionString.TrimEnd(';')};{setting}";

        await conn.OpenAsync(ct).ConfigureAwait(false);
        return conn;
    }

    private async Task OnRowAsync(string? setting, string selectList, Action<DbDataReader> assert, CancellationToken ct = default)
    {
        if (ct == CancellationToken.None)
            ct = TestContext.Current.CancellationToken;

        using var conn = await OpenConnectionAsync(setting, ct).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT " + selectList;
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        assert(reader);
    }
}

[Trait("Category", "Conversion")]
public sealed class NumberOverflowAsStringTest : NumberOverflowAsStringTestBase
{
    public NumberOverflowAsStringTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "Conversion")]
public sealed class NumberOverflowAsStringOldConversionsTest : NumberOverflowAsStringTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public NumberOverflowAsStringOldConversionsTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
