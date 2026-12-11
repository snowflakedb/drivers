using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class BooleanColumnConverterTest
{
    private const string HiddenValue = "[value hidden]";

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void ValueIsTheBoolean(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), true, false);

        Assert.Equal(typeof(bool), converter.FieldType);
        Assert.Equal("BOOLEAN", converter.SnowflakeType);
        Assert.Equal(new ConversionOptions(old, Shape(arrow)), converter.Options);
        Assert.True(Assert.IsType<bool>(converter.GetValue(0)));
        Assert.False(Assert.IsType<bool>(converter.GetValue(1)));
        Assert.True(Assert.IsType<bool>(converter.Get<object>(0)));
        Assert.False(Assert.IsType<bool>(converter.Get<object>(1)));
        Assert.True(converter.Get<bool>(0));
        Assert.False(converter.Get<bool>(1));
        Assert.False(converter.IsNull(0));
        Assert.False(converter.IsDbNull(0));
        Assert.False(converter.IsNull(1));
        Assert.False(converter.IsDbNull(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void NumbersAreOneOrZero(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), true, false);

        Assert.Equal((byte)1, converter.Get<byte>(0));
        Assert.Equal((byte)0, converter.Get<byte>(1));
        Assert.Equal((short)1, converter.Get<short>(0));
        Assert.Equal((short)0, converter.Get<short>(1));
        Assert.Equal(1, converter.Get<int>(0));
        Assert.Equal(0, converter.Get<int>(1));
        Assert.Equal(1L, converter.Get<long>(0));
        Assert.Equal(0L, converter.Get<long>(1));
        Assert.Equal(1m, converter.Get<decimal>(0));
        Assert.Equal(0, DecimalScale(converter.Get<decimal>(0)));
        Assert.Equal(0m, converter.Get<decimal>(1));
        Assert.Equal(0, DecimalScale(converter.Get<decimal>(1)));
        Assert.Equal(1d, converter.Get<double>(0));
        Assert.Equal(0d, converter.Get<double>(1));
        Assert.Equal(1f, converter.Get<float>(0));
        Assert.Equal(0f, converter.Get<float>(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public void CharFailsExceptForOldJson(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), true, false);

        AssertFailsForValue(() => converter.Get<char>(0), typeof(char));
        AssertFailsForValue(() => converter.Get<char>(1), typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldJsonCharIsOneOrZero()
    {
        var json = Bind(old: true, ResultShape.Json, true, false);

        Assert.Equal('1', json.Get<char>(0));
        Assert.Equal('0', json.Get<char>(1));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, "True", "False")]
    [InlineData(false, true, "True", "False")]
    [InlineData(true, false, "1", "0")]
    [InlineData(true, true, "True", "False")]
    public void StringAndCopiesFollowTheMode(bool old, bool arrow, string trueText, string falseText)
    {
        var converter = Bind(old, Shape(arrow), true, false);

        Assert.Equal(trueText, converter.Get<string>(0));
        Assert.Equal(falseText, converter.Get<string>(1));
        AssertCopies(converter, 0, trueText);
        AssertCopies(converter, 1, falseText);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, "True")]
    [InlineData(false, true, "True")]
    [InlineData(true, false, "1")]
    [InlineData(true, true, "True")]
    public void StringIsCultureInvariant(bool old, bool arrow, string trueText)
    {
        var culture = CultureInfo.CurrentCulture;
        var uiCulture = CultureInfo.CurrentUICulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("tr-TR");
        CultureInfo.CurrentUICulture = CultureInfo.CurrentCulture;
        try
        {
            var converter = Bind(old, Shape(arrow), true);

            Assert.Equal(trueText, converter.Get<string>(0));
        }
        finally
        {
            CultureInfo.CurrentCulture = culture;
            CultureInfo.CurrentUICulture = uiCulture;
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void GuidDateTimeTimeSpanAndUnreadableTypesFail(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), true, false);

        AssertFailsForValue(() => converter.Get<Guid>(0), typeof(Guid));
        AssertFailsForValue(() => converter.Get<Guid>(1), typeof(Guid));
        AssertFailsForValue(() => converter.Get<DateTime>(0), typeof(DateTime));
        AssertFailsForValue(() => converter.Get<DateTime>(1), typeof(DateTime));
        AssertFailsForValue(() => converter.Get<TimeSpan>(0), typeof(TimeSpan));
        AssertFailsForValue(() => converter.Get<TimeSpan>(1), typeof(TimeSpan));
        AssertFailsForValue(() => converter.Get<DateTimeOffset>(0), typeof(DateTimeOffset));
        AssertFailsForValue(() => converter.Get<byte[]>(0), typeof(byte[]));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public void NullIsDbNullAndEveryTypedAndCopyGetterFails(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), [null]);

        AssertNullValue(converter);
        AssertTypedGettersFailForNull(converter);
        AssertFailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), typeof(byte[]));
        AssertFailsForNull(() => converter.GetChars(0, 0, null, 0, 0), typeof(char[]));
        AssertFailsForNull(() => converter.GetBytes(0, 0, new byte[1], 0, 1), typeof(byte[]));
        AssertFailsForNull(() => converter.GetChars(0, 0, new char[1], 0, 1), typeof(char[]));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNullCopiesNothingAndEveryTypedGetterFails()
    {
        var arrow = Bind(old: true, ResultShape.Arrow, [null]);

        AssertNullValue(arrow);
        AssertTypedGettersFailForNull(arrow);
        Assert.Equal(0L, arrow.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0L, arrow.GetChars(0, 0, null, 0, 0));
        var bytes = new byte[] { 7 };
        var chars = new[] { '#' };
        Assert.Equal(0L, arrow.GetBytes(0, 0, bytes, 0, 1));
        Assert.Equal(0L, arrow.GetChars(0, 0, chars, 0, 1));
        Assert.Equal(new byte[] { 7 }, bytes);
        Assert.Equal(new[] { '#' }, chars);
        Assert.Equal(
            "dataOffset",
            Assert.Throws<ArgumentException>(() => arrow.GetBytes(0, 1, new byte[1], 0, 1)).ParamName);
        Assert.Equal(
            "dataOffset",
            Assert.Throws<ArgumentException>(() => arrow.GetChars(0, 1, new char[1], 0, 1)).ParamName);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, "True", "False")]
    [InlineData(false, true, "True", "False")]
    [InlineData(true, false, "1", "0")]
    [InlineData(true, true, "True", "False")]
    public void EveryRowIsReadAtItsIndexAcrossBitmapBytes(bool old, bool arrow, string trueText, string falseText)
    {
        var values = Pattern(70);
        var converter = Bind(old, Shape(arrow), values);

        for (var row = 0; row < values.Length; row++)
            AssertRow(converter, row, values[row], trueText, falseText);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, "True", "False")]
    [InlineData(false, true, "True", "False")]
    [InlineData(true, false, "1", "0")]
    [InlineData(true, true, "True", "False")]
    public void SlicedArrayIsReadFromItsOffset(bool old, bool arrow, string trueText, string falseText)
    {
        const int Offset = 13;
        const int Length = 20;
        var values = Pattern(40);
        var sliced = Booleans(values).Slice(Offset, Length);
        var converter = new BooleanColumnConverter(new ConversionOptions(old, Shape(arrow)));
        converter.Bind(sliced);

        for (var row = 0; row < Length; row++)
            AssertRow(converter, row, values[Offset + row], trueText, falseText);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, "True", "False")]
    [InlineData(false, true, "True", "False")]
    [InlineData(true, false, "1", "0")]
    [InlineData(true, true, "True", "False")]
    public void RebindReadsTheNextBatchAndDropsTheCachedText(bool old, bool arrow, string trueText, string falseText)
    {
        var converter = Bind(old, Shape(arrow), true);
        Assert.Equal(trueText, converter.Get<string>(0));
        AssertCopies(converter, 0, trueText);

        converter.Bind(Booleans(false, true));

        Assert.False(converter.Get<bool>(0));
        Assert.Equal(falseText, converter.Get<string>(0));
        AssertCopies(converter, 0, falseText);
        Assert.Equal(trueText, converter.Get<string>(1));

        converter.Bind(Booleans([null]));

        AssertNullValue(converter);
        AssertFailsForNull(() => converter.Get<bool>(0), typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void UnbindDropsTheBatch(bool old, bool arrow)
    {
        var converter = Bind(old, Shape(arrow), true);
        converter.Unbind();

        AssertNullValue(converter);
        AssertFailsForNull(() => converter.Get<bool>(0), typeof(bool));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAnInt64ArrayIsAnInternalErrorAndLeavesTheConverterUnbound()
    {
        var converter = Bind(old: false, ResultShape.Arrow, true);

        AssertUnexpectedArrowType(converter, UnitBatches.Int64(1), "int64");

        AssertNullValue(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingAStringArrayIsAnInternalError()
    {
        var converter = new BooleanColumnConverter(new ConversionOptions(true, ResultShape.Json));

        AssertUnexpectedArrowType(converter, UnitBatches.Strings("true"), "utf8");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BindingADecimalArrayIsAnInternalError()
    {
        var converter = new BooleanColumnConverter(new ConversionOptions(true, ResultShape.Arrow));

        AssertUnexpectedArrowType(converter, UnitBatches.Decimals(1m), "decimal128");
    }

    private static void AssertRow(BooleanColumnConverter converter, int row, bool? expected, string trueText, string falseText)
    {
        if (expected is not { } value)
        {
            Assert.True(converter.IsNull(row));
            Assert.Same(DBNull.Value, converter.GetValue(row));
            Assert.Null(converter.Get<string>(row));
            AssertFailsForNull(() => converter.Get<bool>(row), typeof(bool));
            return;
        }

        Assert.False(converter.IsNull(row));
        Assert.Equal(value, Assert.IsType<bool>(converter.GetValue(row)));
        Assert.Equal(value, converter.Get<bool>(row));
        Assert.Equal(value ? 1 : 0, converter.Get<int>(row));
        Assert.Equal(value ? trueText : falseText, converter.Get<string>(row));
    }

    private static void AssertTypedGettersFailForNull(BooleanColumnConverter converter)
    {
        AssertFailsForNull(() => converter.Get<bool>(0), typeof(bool));
        AssertFailsForNull(() => converter.Get<byte>(0), typeof(byte));
        AssertFailsForNull(() => converter.Get<short>(0), typeof(short));
        AssertFailsForNull(() => converter.Get<int>(0), typeof(int));
        AssertFailsForNull(() => converter.Get<long>(0), typeof(long));
        AssertFailsForNull(() => converter.Get<decimal>(0), typeof(decimal));
        AssertFailsForNull(() => converter.Get<double>(0), typeof(double));
        AssertFailsForNull(() => converter.Get<float>(0), typeof(float));
        AssertFailsForNull(() => converter.Get<char>(0), typeof(char));
        AssertFailsForNull(() => converter.Get<Guid>(0), typeof(Guid));
        AssertFailsForNull(() => converter.Get<DateTime>(0), typeof(DateTime));
        AssertFailsForNull(() => converter.Get<TimeSpan>(0), typeof(TimeSpan));
        AssertFailsForNull(() => converter.Get<DateTimeOffset>(0), typeof(DateTimeOffset));
        AssertFailsForNull(() => converter.Get<byte[]>(0), typeof(byte[]));
    }

    private static void AssertNullValue(BooleanColumnConverter converter)
    {
        Assert.True(converter.IsNull(0));
        Assert.True(converter.IsDbNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Same(DBNull.Value, converter.Get<object>(0));
        Assert.Null(converter.Get<string>(0));
    }

    private static void AssertFailsForValue(Func<object?> read, Type target) => AssertFails(read, target, HiddenValue);

    private static void AssertFailsForNull(Func<object?> read, Type target) => AssertFails(read, target, "NULL");

    private static void AssertFails(Func<object?> read, Type target, string data)
    {
        var exception = ConversionAssert.Fails(read, "BOOLEAN", target);

        Assert.Equal(data, exception.Args[0]);
        Assert.Null(exception.InnerException);
        Assert.Equal(270003, exception.VendorCode);
        Assert.Equal($"Failed to convert data {data} from type BOOLEAN to type {target.Name}.", exception.PublicMessage);
    }

    private static void AssertUnexpectedArrowType(BooleanColumnConverter converter, IArrowArray array, string arrowType)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(array));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(270001, exception.VendorCode);
        Assert.Equal($"Unexpected Arrow type {arrowType} for a BOOLEAN column.", Assert.Single(exception.Args));
    }

    private static void AssertCopies(BooleanColumnConverter converter, int row, string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        Assert.Equal(bytes.LongLength, converter.GetBytes(row, 0, null, 0, 0));
        Assert.Equal(bytes.LongLength, converter.GetBytes(row, bytes.LongLength + 5, null, 0, 0));
        Assert.Equal(text.Length, (int)converter.GetChars(row, 0, null, 0, 0));

        for (var offset = 0; offset <= text.Length; offset++)
        {
            for (var length = 0; length <= text.Length + 1; length++)
            {
                var count = Math.Min(length, text.Length - offset);

                var byteBuffer = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Assert.Equal(count, converter.GetBytes(row, offset, byteBuffer, 1, length));
                var expectedBytes = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                System.Array.Copy(bytes, offset, expectedBytes, 1, count);
                Assert.Equal(expectedBytes, byteBuffer);

                var charBuffer = Enumerable.Repeat('#', length + 1).ToArray();
                Assert.Equal(count, converter.GetChars(row, offset, charBuffer, 1, length));
                var expectedChars = Enumerable.Repeat('#', length + 1).ToArray();
                text.CopyTo(offset, expectedChars, 1, count);
                Assert.Equal(expectedChars, charBuffer);
            }
        }

        var tail = new byte[1];
        Assert.Equal(
            "dataOffset",
            Assert.Throws<ArgumentException>(() => converter.GetBytes(row, bytes.LongLength + 1, tail, 0, 1)).ParamName);
        var chars = new char[1];
        Assert.Equal(
            "dataOffset",
            Assert.Throws<ArgumentException>(() => converter.GetChars(row, text.Length + 1L, chars, 0, 1)).ParamName);
    }

    private static bool?[] Pattern(int count) =>
        Enumerable.Range(0, count).Select(static i => i % 5 == 3 ? (bool?)null : i % 3 == 0).ToArray();

    private static int DecimalScale(decimal value) => (decimal.GetBits(value)[3] >> 16) & 0xFF;

    private static ResultShape Shape(bool arrow) => arrow ? ResultShape.Arrow : ResultShape.Json;

    private static BooleanColumnConverter Bind(bool old, ResultShape shape, params bool?[] values)
    {
        var converter = new BooleanColumnConverter(new ConversionOptions(old, shape));
        converter.Bind(Booleans(values));
        return converter;
    }

    private static BooleanArray Booleans(params bool?[] values)
    {
        var builder = new BooleanArray.Builder();
        foreach (var value in values)
        {
            if (value is { } present)
                builder.Append(present);
            else
                builder.AppendNull();
        }

        return builder.Build();
    }
}
