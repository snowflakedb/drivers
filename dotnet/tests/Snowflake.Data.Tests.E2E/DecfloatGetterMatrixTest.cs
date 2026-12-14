extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Getter coverage for DECFLOAT. The shared scenarios stay in decfloat.feature.
/// </summary>
public abstract class DecfloatGetterMatrixTestBase : IClassFixture<ITFixture>
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredType = 270062;
    private const string Digits32 = "12345678901234567890123456789012";
    private const string Digits38 = "12345678901234567890123456789012345678";
    private const string Digits39Rounded = "1.2345678901234567890123456789012345679E38";
    private const string FloatTenth = "0.10000000000000000555111512312578270212";
    private const string OneE38 = "99999999999999997748809823456034029568";
    private const string OneE100 = "1.0000000000000000159028911097599180468E100";
    private const string OneEMinus100 = "1.0000000000000000199918998026028836196E-100";
    private const string Fraction28 = "1234567890123456789012345.6789";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected DecfloatGetterMatrixTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // Given a DECFLOAT column named VALUE
    // When its metadata is read
    // Then the field type is string and the Snowflake type name is DECFLOAT
    [SnowflakeFact]
    public async Task MetadataIsDecfloatAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "0::DECFLOAT AS VALUE", reader =>
        {
            Assert.Equal(typeof(string), reader.GetFieldType(0));
            Assert.Equal("DECFLOAT", reader.GetDataTypeName(0));
            Assert.False(reader.IsDBNull(0));

            var table = reader.GetSchemaTable();
            Assert.NotNull(table);
            var column = Assert.Single(table.Rows.Cast<DataRow>());
            Assert.Equal("VALUE", column[SchemaTableColumn.ColumnName]);
            Assert.Equal(typeof(string), column[SchemaTableColumn.DataType]);
            Assert.Equal(SFDataType.DECFLOAT, (SFDataType)column[SchemaTableColumn.ProviderType]);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetValue and GetString read it
    // Then default mode returns the Arrow text and old-conversions mode returns that shape's text
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetValueAndGetStringReturnTheLaneTextAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var expected = TextForLane(text);
            Assert.Equal(expected, Assert.IsType<string>(reader.GetValue(0)));
            Assert.Equal(expected, reader.GetString(0));
            using var chars = reader.GetTextReader(0);
            Assert.Equal(expected, chars.ReadToEnd());
            Assert.Equal(expected, reader.GetFieldValue<string>(0));
            Assert.Equal(expected, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<Guid>(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetChar reads it
    // Then default mode throws and old-conversions mode returns the first character of that shape's text
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetCharThrowsByDefaultAndReadsTheFirstCharacterWithOldConversionsAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#decfloat-get-char-throws") && !OldConversionsFlag.IsEnabled)
            {
                AssertConversion(() => reader.GetChar(0));
                return;
            }

            Assert.Equal(TextForLane(text)[0], reader.GetChar(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetBoolean reads it
    // Then default mode is false only for zero, old JSON uses the first character, and old Arrow throws
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetBooleanIsFalseOnlyForZeroByDefaultAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#decfloat-get-boolean-nonzero") && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                Assert.Equal(text != "0", reader.GetBoolean(0));
                return;
            }

            if (!ResultFormatLane.IsJson)
            {
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
                return;
            }

            var first = TextForLane(text)[0];
            Assert.Equal(first is '1' or 't' or 'T', reader.GetBoolean(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetByte reads it
    // Then default mode returns the integer when it is in range, old JSON parses the text, and old Arrow throws
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetByteReadsAnIntegralValueInRangeAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var newDriver = BehaviorDifference.NewDriverOnly("BD#decfloat-integer-getters-exact-or-fail");
            if (newDriver && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson))
            {
                AssertDefaultInteger(text, byte.MinValue, byte.MaxValue, () => reader.GetByte(0));
                return;
            }

            if (!ResultFormatLane.IsJson)
            {
                Assert.Throws<InvalidCastException>(() => reader.GetByte(0));
                return;
            }

            AssertOracle(
                () => reader.GetByte(0),
                () =>
                {
                    var wide = FastParseInt32(ShapeText(text));
                    if (wide < byte.MinValue || wide > byte.MaxValue)
                        throw new OverflowException();

                    return (byte)wide;
                },
                newDriver ? () => AssertDefaultInteger(text, byte.MinValue, byte.MaxValue, () => reader.GetByte(0)) : null);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When the integer getters read it
    // Then default mode returns the integer only when the value is integral and in range
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task IntegerGettersReadAnIntegralValueInRangeAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#decfloat-integer-getters-exact-or-fail") && !OldConversionsFlag.IsEnabled)
            {
                AssertDefaultInteger(text, long.MinValue, long.MaxValue, () => reader.GetInt64(0));
                AssertDefaultInteger(text, int.MinValue, int.MaxValue, () => reader.GetInt32(0));
                AssertDefaultInteger(text, short.MinValue, short.MaxValue, () => reader.GetInt16(0));
                return;
            }

            var source = ShapeText(text);
            var newDriver = BehaviorDifference.NewDriverOnly("BD#decfloat-integer-getters-exact-or-fail");
            AssertOldInteger(
                source,
                () => reader.GetInt64(0),
                FastParseInt64,
                static value => Convert.ToInt64(value),
                newDriver ? () => AssertDefaultInteger(text, long.MinValue, long.MaxValue, () => reader.GetInt64(0)) : null);
            AssertOldInteger(
                source,
                () => reader.GetInt32(0),
                FastParseInt32,
                static value => Convert.ToInt32(value),
                newDriver ? () => AssertDefaultInteger(text, int.MinValue, int.MaxValue, () => reader.GetInt32(0)) : null);
            AssertOldInteger(
                source,
                () => reader.GetInt16(0),
                value => (short)Narrow(FastParseInt32(value), short.MinValue, short.MaxValue),
                static value => Convert.ToInt16(value),
                newDriver ? () => AssertDefaultInteger(text, short.MinValue, short.MaxValue, () => reader.GetInt16(0)) : null);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetDecimal reads it
    // Then default mode returns the nearest decimal and old-conversions mode parses that shape's text without an exponent
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetDecimalIsTheNearestDecimalByDefaultAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var newDriver = BehaviorDifference.NewDriverOnly("BD#decfloat-get-decimal-nearest");
            if (newDriver && !OldConversionsFlag.IsEnabled)
            {
                AssertNearestDecimal();
                return;
            }

            var source = TextForLane(text);
            try
            {
                var value = ResultFormatLane.IsJson
                    ? decimal.Parse(source, NumberStyles.Number, CultureInfo.InvariantCulture)
                    : Convert.ToDecimal(source);
                Assert.Equal(value, reader.GetDecimal(0));
            }
            catch (FormatException)
            {
                if (newDriver)
                    AssertNearestDecimal();
                else
                    GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(FormatException), typeof(FormatException));
            }
            catch (OverflowException)
            {
                if (newDriver)
                    AssertNearestDecimal();
                else
                    GetterMatrix.AssertFails(() => reader.GetDecimal(0), typeof(OverflowException), typeof(OverflowException));
            }

            void AssertNearestDecimal()
            {
                if (TryNearestDecimal(text, out var nearest))
                    Assert.Equal(nearest, reader.GetDecimal(0));
                else
                    AssertConversion(() => reader.GetDecimal(0));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetDouble and GetFloat read it
    // Then GetDouble parses the text and default GetFloat rejects a finite value outside the float range
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetDoubleIsTheNearestValueAndGetFloatRejectsAnOverflowAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var newDriver = BehaviorDifference.NewDriverOnly("BD#decfloat-get-float-finite-or-fail");
            var parsed = double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out var value);
            if (!parsed)
                value = text[0] == '-' ? double.NegativeInfinity : double.PositiveInfinity;

            if (parsed || BehaviorDifference.NewDriverOnly("BD#decfloat-get-double-infinity-outside-range"))
                Assert.Equal(value, reader.GetDouble(0));
            else
                Assert.Throws<OverflowException>(() => reader.GetDouble(0));

            if (newDriver && !OldConversionsFlag.IsEnabled)
            {
                if (double.IsInfinity(value) || float.IsInfinity((float)value))
                    AssertConversion(() => reader.GetFloat(0));
                else
                    Assert.Equal((float)value, reader.GetFloat(0));

                return;
            }

            if (float.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out _))
                Assert.Equal((float)value, reader.GetFloat(0));
            else if (newDriver)
                AssertConversion(() => reader.GetFloat(0));
            else
                Assert.Throws<OverflowException>(() => reader.GetFloat(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetBytes and GetChars copy it
    // Then they copy that lane's text
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GetBytesAndGetCharsCopyTheTextAsync(string sql, string text)
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            var source = TextForLane(text);
            GetterMatrix.AssertChars(reader, 0, source);
            GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(source));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given the DECFLOAT value 1.5
    // When GetDateTime reads it
    // Then default mode throws and old Arrow returns 5 January of the current year
    [SnowflakeFact]
    public async Task GetDateTimeOfOneAndAHalfThrowsByDefaultAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "1.5::DECFLOAT", reader =>
        {
            if (BehaviorDifference.NewDriverOnly("BD#decfloat-get-date-time-throws") && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                AssertConversion(() => reader.GetDateTime(0));
                return;
            }

            if (!ResultFormatLane.IsJson)
            {
                Assert.Equal(DateTime.Parse("1.5", CultureInfo.InvariantCulture), reader.GetDateTime(0));
                return;
            }

            GetterMatrix.AssertFails(() => reader.GetDateTime(0), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a DECFLOAT value
    // When GetGuid, GetTimeSpan, GetArray, GetMap, or GetObject reads it
    // Then Guid and TimeSpan fail as conversions and the structured getters throw 270062
    [SnowflakeTheory]
    [MemberData(nameof(Texts))]
    public async Task GuidTimeSpanAndStructuredGettersThrowAsync(string sql, string text)
    {
        _ = text;
        await GetterMatrix.OnRowAsync(_fixture, _output, sql, reader =>
        {
            GetterMatrix.AssertFails(() => reader.GetGuid(0), typeof(FormatException), typeof(FormatException));
            GetterMatrix.AssertFails(() => ReadTimeSpan(reader), typeof(OldSnowflakeDbException), typeof(OldSnowflakeDbException));
            GetterMatrix.AssertSnowflakeError(ReadObject, StructuredType);
            GetterMatrix.AssertSnowflakeError(ReadArray, StructuredType);
            GetterMatrix.AssertSnowflakeError(ReadMap, StructuredType);

            void ReadObject()
            {
                if (reader is OldSnowflakeDbDataReader old)
                    old.GetObject<object>(0);
                else
                    Assert.IsType<SnowflakeDbDataReader>(reader).GetObject<object>(0);
            }

            void ReadArray()
            {
                if (reader is OldSnowflakeDbDataReader old)
                    old.GetArray<int>(0);
                else
                    Assert.IsType<SnowflakeDbDataReader>(reader).GetArray<int>(0);
            }

            void ReadMap()
            {
                if (reader is OldSnowflakeDbDataReader old)
                    old.GetMap<string, int>(0);
                else
                    Assert.IsType<SnowflakeDbDataReader>(reader).GetMap<string, int>(0);
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a 32-digit integral DECFLOAT value
    // When GetGuid reads it
    // Then the digits parse as a Guid
    [SnowflakeFact]
    public async Task GetGuidParsesThirtyTwoIntegralDigitsAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, $"'{Digits32}'::DECFLOAT", reader =>
        {
            Assert.Equal(new Guid(Digits32), reader.GetGuid(0));
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Given a NULL DECFLOAT value
    // When the row is read
    // Then IsDBNull is true, GetValue is DBNull, and the typed getters follow the lane
    [SnowflakeFact]
    public async Task NullRowAsync()
    {
        await GetterMatrix.OnRowAsync(_fixture, _output, "NULL::DECFLOAT", reader =>
        {
            Assert.True(reader.IsDBNull(0));
            Assert.Same(DBNull.Value, reader.GetValue(0));
            Assert.Null(reader.GetString(0));
            Assert.Equal(string.Empty, reader.GetTextReader(0).ReadToEnd());
            Assert.Same(DBNull.Value, reader.GetFieldValue<object>(0));
            Assert.Throws<InvalidCastException>(() => reader.GetFieldValue<string>(0));

            var newDriver = BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw");
            if (newDriver && !(OldConversionsFlag.IsEnabled && !ResultFormatLane.IsJson))
            {
                AssertConversion(() => reader.GetChar(0));
                AssertConversion(() => reader.GetBytes(0, 0, null, 0, 0));
                AssertConversion(() => reader.GetChars(0, 0, null, 0, 0));
                AssertConversion(() => reader.GetStream(0));
                AssertConversion(() => reader.GetInt32(0));
                AssertConversion(() => reader.GetBoolean(0));
                AssertConversion(() => reader.GetDecimal(0));
                AssertConversion(() => reader.GetDateTime(0));
                AssertConversion(() => reader.GetGuid(0));
                AssertConversion(() => ReadTimeSpan(reader));
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<NullReferenceException>(() => reader.GetChar(0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, new byte[1], 0, 1));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, new char[1], 0, 1));
                Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
                Assert.Throws<InvalidCastException>(() => reader.GetGuid(0));
            }
            else
            {
                Assert.Equal(0, reader.GetBytes(0, 0, null, 0, 0));
                Assert.Equal(0, reader.GetChars(0, 0, null, 0, 0));
                Assert.Equal(0, reader.GetBytes(0, 0, new byte[1], 0, 1));
                Assert.Equal(0, reader.GetChars(0, 0, new char[1], 0, 1));
                using var stream = reader.GetStream(0);
                Assert.Equal(-1, stream.ReadByte());
                if (newDriver)
                {
                    AssertConversion(() => reader.GetChar(0));
                    AssertConversion(() => reader.GetGuid(0));
                }
                else
                {
                    Assert.Throws<InvalidCastException>(() => reader.GetChar(0));
                    Assert.Throws<ArgumentNullException>(() => reader.GetGuid(0));
                }
            }

            if (newDriver)
            {
                AssertConversion(() => reader.GetInt32(0));
                AssertConversion(() => reader.GetBoolean(0));
                AssertConversion(() => reader.GetDecimal(0));
                AssertConversion(() => reader.GetDateTime(0));
                AssertConversion(() => ReadTimeSpan(reader));
            }
            else
            {
                Assert.Throws<InvalidCastException>(() => reader.GetInt32(0));
                Assert.Throws<InvalidCastException>(() => reader.GetBoolean(0));
                Assert.Throws<InvalidCastException>(() => reader.GetDecimal(0));
                Assert.Throws<InvalidCastException>(() => reader.GetDateTime(0));
                Assert.Throws<InvalidCastException>(() => ReadTimeSpan(reader));
            }
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    public static IEnumerable<object[]> Texts()
    {
        yield return ["0::DECFLOAT", "0"];
        yield return ["1.5::DECFLOAT", "1.5"];
        yield return ["-1.5::DECFLOAT", "-1.5"];
        yield return ["0.5::DECFLOAT", "0.5"];
        yield return ["20::DECFLOAT", "20"];
        yield return ["255::DECFLOAT", "255"];
        yield return ["256::DECFLOAT", "256"];
        yield return ["40000::DECFLOAT", "40000"];
        yield return ["123.456789::DECFLOAT", "123.456789"];
        yield return ["1e100::DECFLOAT", OneE100];
        yield return ["1e-100::DECFLOAT", OneEMinus100];
        yield return ["1e38::DECFLOAT", OneE38];
        yield return ["'1.23e38'::DECFLOAT", "1.23E38"];
        yield return [$"'{Digits38}'::DECFLOAT", Digits38];
        yield return ["'123456789012345678901234567890123456789'::DECFLOAT", Digits39Rounded];
        yield return ["'1E+16384'::DECFLOAT", "1E16384"];
        yield return ["'1E-16383'::DECFLOAT", "1E-16383"];
        yield return ["'-1.234E+8000'::DECFLOAT", "-1.234E8000"];
        yield return ["0.1::FLOAT::DECFLOAT", FloatTenth];
        yield return [$"{Fraction28}::DECFLOAT", Fraction28];
    }

    private static TimeSpan ReadTimeSpan(DbDataReader reader) =>
        reader is OldSnowflakeDbDataReader old
            ? old.GetTimeSpan(0)
            : Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);

    private static string TextForLane(string arrow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#decfloat-get-string-arrow-format")
            && (!OldConversionsFlag.IsEnabled || (arrow == FloatTenth && OldConversionsFlag.IsOldJsonOnNewDriver)))
            return arrow;

        return ShapeText(arrow);
    }

    private static string ShapeText(string arrow) =>
        ResultFormatLane.IsJson ? JsonForm(arrow) : arrow;

    private static string JsonForm(string arrow) =>
        arrow == FloatTenth ? "1.0000000000000000555111512312578270212e-1" : arrow.Replace('E', 'e');

    private static void AssertConversion(Action read) =>
        Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(read).ErrorCode);

    private static void AssertDefaultInteger<T>(string arrow, long min, long max, Func<T> read)
        where T : struct
    {
        if (long.TryParse(arrow, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value)
            && value >= min
            && value <= max)
        {
            Assert.Equal((T)Convert.ChangeType(value, typeof(T), CultureInfo.InvariantCulture), read());
            return;
        }

        AssertConversion(() => read());
    }

    private static bool TryNearestDecimal(string arrow, out decimal value)
    {
        if (arrow is "1E-16383" or OneEMinus100)
        {
            value = 0m;
            return true;
        }

        try
        {
            value = decimal.Parse(arrow, NumberStyles.Number, CultureInfo.InvariantCulture);
            return true;
        }
        catch (FormatException)
        {
            value = 0m;
            return false;
        }
        catch (OverflowException)
        {
            value = 0m;
            return false;
        }
    }

    private static void AssertOldInteger<T>(
        string text,
        Func<T> read,
        Func<string, T> json,
        Func<string, T> arrow,
        Action? assertDefault)
    {
        AssertOracle(read, () => ResultFormatLane.IsJson ? json(text) : arrow(text), assertDefault);
    }

    private static void AssertOracle<T>(Func<T> read, Func<T> oracle, Action? assertDefault)
    {
        T expected;
        try
        {
            expected = oracle();
        }
        catch (OverflowException)
        {
            if (assertDefault is null)
                Assert.Throws<OverflowException>(() => read());
            else
                assertDefault();

            return;
        }
        catch (FormatException)
        {
            if (assertDefault is null)
                Assert.Throws<FormatException>(() => read());
            else
                assertDefault();

            return;
        }

        Assert.Equal(expected, read());
    }

    private static int Narrow(int value, int min, int max)
    {
        if (value < min || value > max)
            throw new OverflowException();

        return value;
    }

    private static int FastParseInt32(string text) => ScanInt32(text);

    private static long FastParseInt64(string text)
    {
        var result = 0L;
        var index = 0;
        var negative = false;
        if (text.Length > 0 && text[0] == '-')
        {
            negative = true;
            index++;
        }

        for (; index < text.Length; index++)
        {
            if ((ulong)result > 0x7fffffffffffffff / 10)
                throw new OverflowException();

            var digit = text[index] - '0';
            if ((uint)digit > 9)
                throw new FormatException();

            result = unchecked(result * 10 + digit);
        }

        if (negative)
        {
            result = unchecked(-result);
            if (result > 0)
                throw new OverflowException();
        }
        else if (result < 0)
        {
            throw new OverflowException();
        }

        return result;
    }

    private static int ScanInt32(string text)
    {
        var result = 0;
        var index = 0;
        var negative = false;
        if (text.Length > 0 && text[0] == '-')
        {
            negative = true;
            index++;
        }

        for (; index < text.Length; index++)
        {
            if ((uint)result > 0x7fffffff / 10)
                throw new OverflowException();

            var digit = text[index] - '0';
            if ((uint)digit > 9)
                throw new FormatException();

            result = unchecked(result * 10 + digit);
        }

        if (negative)
        {
            result = unchecked(-result);
            if (result > 0)
                throw new OverflowException();
        }
        else if (result < 0)
        {
            throw new OverflowException();
        }

        return result;
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DecfloatGetterMatrixTest : DecfloatGetterMatrixTestBase
{
    public DecfloatGetterMatrixTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DecfloatGetterMatrixOldConversionsTest : DecfloatGetterMatrixTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public DecfloatGetterMatrixOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
