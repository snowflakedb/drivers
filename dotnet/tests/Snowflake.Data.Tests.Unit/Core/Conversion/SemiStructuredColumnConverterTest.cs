using System.Globalization;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class SemiStructuredColumnConverterTest
{
    internal const string PrettyObject = "{\n  \"a\": 1,\n  \"b\": \"x\"\n}";
    internal const string EmptyObject = "{}";
    private const string NestedObject = "{\n  \"outer\": {\n    \"inner\": [\n      1,\n      2\n    ]\n  }\n}";
    private const string UnicodeKeyObject = "{\n  \"zażółć\": \"gęślą\"\n}";
    private const string NullValueObject = "{\n  \"a\": null\n}";

    private static readonly SFDataType[] SemiStructuredTypes = [SFDataType.VARIANT, SFDataType.OBJECT];
    private static readonly string[] ObjectTexts = [PrettyObject, EmptyObject, NestedObject, UnicodeKeyObject, NullValueObject];
    private static readonly ConversionMode[] Modes = [ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow];

    public static TheoryData<SFDataType> Types
    {
        get
        {
            var data = new TheoryData<SFDataType>();
            foreach (var type in SemiStructuredTypes)
                data.Add(type);
            return data;
        }
    }

    public static TheoryData<SFDataType, string> TypesAndObjectTexts
    {
        get
        {
            var data = new TheoryData<SFDataType, string>();
            foreach (var type in SemiStructuredTypes)
            {
                foreach (var text in ObjectTexts)
                    data.Add(type, text);
            }

            return data;
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void ValueStringAndObjectAreTheJsonTextInEveryMode(SFDataType type)
    {
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, PrettyObject, EmptyObject, NestedObject, UnicodeKeyObject, NullValueObject);

            Assert.Equal(typeof(string), converter.FieldType);
            Assert.Equal(PrettyObject, Assert.IsType<string>(converter.GetValue(0)));
            Assert.Equal(PrettyObject, converter.Get<string>(0));
            Assert.Equal(PrettyObject, converter.Get<object>(0));
            Assert.Equal(EmptyObject, converter.GetValue(1));
            Assert.Equal(EmptyObject, converter.Get<string>(1));
            Assert.Equal(NestedObject, converter.Get<string>(2));
            Assert.Equal(UnicodeKeyObject, converter.Get<string>(3));
            Assert.False(converter.IsNull(4));
            Assert.Equal(NullValueObject, converter.GetValue(4));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void SqlNullIsDbNullAndAStringReadIsNullInEveryMode(SFDataType type)
    {
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, [null]);

            Assert.True(converter.IsNull(0));
            Assert.True(converter.IsDbNull(0));
            Assert.Same(DBNull.Value, converter.GetValue(0));
            Assert.Same(DBNull.Value, converter.Get<object>(0));
            Assert.Null(converter.Get<string>(0));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void NullTypedReadsAreConversionErrorsNamingTheTypeInEveryMode(SFDataType type)
    {
        var name = type.ToString();
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, [null]);

            ConversionAssert.FailsForNull(() => converter.Get<char>(0), name, typeof(char));
            ConversionAssert.FailsForNull(() => converter.Get<bool>(0), name, typeof(bool));
            ConversionAssert.FailsForNull(() => converter.Get<long>(0), name, typeof(long));
            ConversionAssert.FailsForNull(() => converter.Get<int>(0), name, typeof(int));
            ConversionAssert.FailsForNull(() => converter.Get<short>(0), name, typeof(short));
            ConversionAssert.FailsForNull(() => converter.Get<byte>(0), name, typeof(byte));
            ConversionAssert.FailsForNull(() => converter.Get<decimal>(0), name, typeof(decimal));
            ConversionAssert.FailsForNull(() => converter.Get<double>(0), name, typeof(double));
            ConversionAssert.FailsForNull(() => converter.Get<float>(0), name, typeof(float));
            ConversionAssert.FailsForNull(() => converter.Get<DateTime>(0), name, typeof(DateTime));
            ConversionAssert.FailsForNull(() => converter.Get<Guid>(0), name, typeof(Guid));
            ConversionAssert.FailsForNull(() => converter.Get<TimeSpan>(0), name, typeof(TimeSpan));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void DefaultAndOldJsonNullCopiesAreConversionErrors(SFDataType type)
    {
        var name = type.ToString();
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson })
        {
            var converter = Load(type, mode, [null]);

            ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, null, 0, 0), name, typeof(byte[]));
            ConversionAssert.FailsForNull(() => converter.GetBytes(0, 0, new byte[1], 0, 1), name, typeof(byte[]));
            ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), name, typeof(char[]));
            ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, new char[1], 0, 1), name, typeof(char[]));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void OldArrowNullCopiesAreEmpty(SFDataType type)
    {
        var converter = Load(type, ConversionMode.OldArrow, [null]);

        Assert.Equal(0, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0, converter.GetBytes(0, 0, new byte[1], 0, 1));
        Assert.Equal(0, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(0, converter.GetChars(0, 0, new char[1], 0, 1));
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetBytes(0, 1, new byte[1], 0, 1)).ParamName);
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetChars(0, 1, new char[1], 0, 1)).ParamName);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndObjectTexts))]
    public void CharOfAnObjectIsAConversionErrorInDefaultModeAndTheOpeningBraceInOldMode(SFDataType type, string text)
    {
        ConversionAssert.Fails(() => Load(type, ConversionMode.Default, text).Get<char>(0), type.ToString(), typeof(char));

        Assert.Equal('{', Load(type, ConversionMode.OldJson, text).Get<char>(0));
        Assert.Equal('{', Load(type, ConversionMode.OldArrow, text).Get<char>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndObjectTexts))]
    public void OldJsonBooleanOfAnObjectIsFalseBecauseTheFirstCharacterIsABrace(SFDataType type, string text)
    {
        Assert.False(Load(type, ConversionMode.OldJson, text).Get<bool>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndObjectTexts))]
    public void DefaultAndOldArrowBooleanOfAnObjectAreConversionErrors(SFDataType type, string text)
    {
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldArrow })
            ConversionAssert.Fails(() => Load(type, mode, text).Get<bool>(0), type.ToString(), typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndObjectTexts))]
    public void NumbersOfAnObjectAreConversionErrorsInEveryMode(SFDataType type, string text)
    {
        var name = type.ToString();
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, text);

            ConversionAssert.Fails(() => converter.Get<byte>(0), name, typeof(byte));
            ConversionAssert.Fails(() => converter.Get<short>(0), name, typeof(short));
            ConversionAssert.Fails(() => converter.Get<int>(0), name, typeof(int));
            ConversionAssert.Fails(() => converter.Get<long>(0), name, typeof(long));
            ConversionAssert.Fails(() => converter.Get<decimal>(0), name, typeof(decimal));
            ConversionAssert.Fails(() => converter.Get<double>(0), name, typeof(double));
            ConversionAssert.Fails(() => converter.Get<float>(0), name, typeof(float));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndObjectTexts))]
    public void GuidDateTimeAndTimeSpanOfAnObjectAreConversionErrorsInEveryMode(SFDataType type, string text)
    {
        var name = type.ToString();
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, text);

            ConversionAssert.Fails(() => converter.Get<Guid>(0), name, typeof(Guid));
            ConversionAssert.Fails(() => converter.Get<DateTime>(0), name, typeof(DateTime));
            ConversionAssert.Fails(() => converter.Get<TimeSpan>(0), name, typeof(TimeSpan));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void BytesAreUtf8ExceptOldArrowWhichReplacesNonAsciiWithQuestionMarks(SFDataType type)
    {
        const string Text = "{\"zażółć\":1}";
        byte[] utf8 = [0x7B, 0x22, 0x7A, 0x61, 0xC5, 0xBC, 0xC3, 0xB3, 0xC5, 0x82, 0xC4, 0x87, 0x22, 0x3A, 0x31, 0x7D];
        byte[] ascii = [0x7B, 0x22, 0x7A, 0x61, 0x3F, 0x3F, 0x3F, 0x3F, 0x22, 0x3A, 0x31, 0x7D];

        Assert.Equal(utf8, ReadBytes(Load(type, ConversionMode.Default, Text), 0));
        Assert.Equal(utf8, ReadBytes(Load(type, ConversionMode.OldJson, Text), 0));
        Assert.Equal(ascii, ReadBytes(Load(type, ConversionMode.OldArrow, Text), 0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void CharsAreTheJsonTextInUtf16UnitsInEveryMode(SFDataType type)
    {
        const string Text = "{\"😀\":\"ż\"}";
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, Text, UnicodeKeyObject);
            var buffer = new char[UnicodeKeyObject.Length];

            Assert.Equal(10, converter.GetChars(0, 0, null, 0, 0));
            Assert.Equal(UnicodeKeyObject.Length, converter.GetChars(1, 0, null, 0, 0));
            Assert.Equal(UnicodeKeyObject.Length, converter.GetChars(1, 0, buffer, 0, buffer.Length));
            Assert.Equal(UnicodeKeyObject, new string(buffer));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void EmptyObjectCopiesTheTwoBraces(SFDataType type)
    {
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, EmptyObject);
            var chars = new char[2];
            var bytes = new byte[2];

            Assert.Equal(2, converter.GetChars(0, 0, null, 0, 0));
            Assert.Equal(2, converter.GetChars(0, 0, chars, 0, 2));
            Assert.Equal(['{', '}'], chars);
            Assert.Equal(2, converter.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(2, converter.GetBytes(0, 0, bytes, 0, 2));
            Assert.Equal(new byte[] { 0x7B, 0x7D }, bytes);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void CopiesReportTheLengthForANullBufferAndCopyFromTheOffset(SFDataType type)
    {
        const string Text = "{\"a\":\"x\"}";
        var converter = Load(type, ConversionMode.Default, Text);
        var chars = new char[4];
        var bytes = new byte[4];

        Assert.Equal(9, converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(9, converter.GetChars(0, 100, null, 0, 0));
        Assert.Equal(3, converter.GetChars(0, 1, chars, 1, 3));
        Assert.Equal(['\0', '"', 'a', '"'], chars);
        Assert.Equal(4, converter.GetChars(0, 4, chars, 0, 4));
        Assert.Equal([':', '"', 'x', '"'], chars);
        Assert.Equal(1, converter.GetChars(0, 8, chars, 0, 4));
        Assert.Equal('}', chars[0]);
        Assert.Equal(0, converter.GetChars(0, 9, chars, 0, 4));
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetChars(0, 10, chars, 0, 4)).ParamName);

        Assert.Equal(9, converter.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(9, converter.GetBytes(0, 100, null, 0, 0));
        Assert.Equal(3, converter.GetBytes(0, 1, bytes, 1, 3));
        Assert.Equal(new byte[] { 0, 0x22, 0x61, 0x22 }, bytes);
        Assert.Equal(4, converter.GetBytes(0, 4, bytes, 0, 4));
        Assert.Equal(new byte[] { 0x3A, 0x22, 0x78, 0x22 }, bytes);
        Assert.Equal(1, converter.GetBytes(0, 8, bytes, 0, 4));
        Assert.Equal(0x7D, bytes[0]);
        Assert.Equal(0, converter.GetBytes(0, 9, bytes, 0, 4));
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetBytes(0, 10, bytes, 0, 4)).ParamName);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void SlicedArrayIsReadFromItsOffset(SFDataType type)
    {
        var converter = new SemiStructuredColumnConverter(type, ConversionOptions.Default);
        converter.Bind(UnitBatches.Strings(EmptyObject, NestedObject, null, PrettyObject, UnicodeKeyObject, EmptyObject).Slice(2, 3));

        Assert.True(converter.IsNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Equal(PrettyObject, converter.Get<string>(1));
        Assert.Equal(UnicodeKeyObject, converter.GetValue(2));
        Assert.Equal(UnicodeKeyObject.Length, converter.GetChars(2, 0, null, 0, 0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void RebindReadsTheNextBatchAndDropsTheCachedText(SFDataType type)
    {
        var converter = Load(type, ConversionMode.Default, PrettyObject);
        Assert.Equal(PrettyObject, converter.Get<string>(0));
        Assert.Equal(PrettyObject.Length, converter.GetBytes(0, 0, null, 0, 0));

        converter.Bind(UnitBatches.Strings(EmptyObject));

        Assert.Equal(EmptyObject, converter.Get<string>(0));
        Assert.Equal(2, converter.GetBytes(0, 0, null, 0, 0));

        converter.Bind(UnitBatches.Strings([null]));

        Assert.Same(DBNull.Value, converter.GetValue(0));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), type.ToString(), typeof(char));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void UnbindDropsTheBatch(SFDataType type)
    {
        var converter = Load(type, ConversionMode.Default, PrettyObject);
        converter.Unbind();

        Assert.True(converter.IsNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), type.ToString(), typeof(char));
        ConversionAssert.FailsForNull(() => converter.GetChars(0, 0, null, 0, 0), type.ToString(), typeof(char[]));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void BindingAnInt64ArrayIsAnInternalErrorAndLeavesTheConverterUnbound(SFDataType type)
    {
        var converter = Load(type, ConversionMode.Default, PrettyObject);

        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(UnitBatches.Int64(1)));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal($"Unexpected Arrow type int64 for a {type} column.", Assert.Single(exception.Args));
        Assert.True(converter.IsNull(0));
    }

    internal static SemiStructuredColumnConverter Load(SFDataType type, ConversionMode mode, params string?[] values)
    {
        var converter = new SemiStructuredColumnConverter(type, Options(mode));
        converter.Bind(UnitBatches.Strings(values));
        return converter;
    }

    private static ConversionOptions Options(ConversionMode mode) => mode switch
    {
        ConversionMode.Default => ConversionOptions.Default,
        ConversionMode.OldJson => new ConversionOptions(true, ResultShape.Json),
        ConversionMode.OldArrow => new ConversionOptions(true, ResultShape.Arrow),
        _ => throw new ArgumentOutOfRangeException(nameof(mode), mode, null),
    };

    private static byte[] ReadBytes(SemiStructuredColumnConverter converter, int row)
    {
        var length = (int)converter.GetBytes(row, 0, null, 0, 0);
        var buffer = new byte[length];
        Assert.Equal(length, (int)converter.GetBytes(row, 0, buffer, 0, buffer.Length));
        return buffer;
    }
}

[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class SemiStructuredColumnConverterCultureCollection
{
    public const string Name = "SemiStructuredColumnConverterCulture";
}

[Collection(SemiStructuredColumnConverterCultureCollection.Name)]
[Trait("Category", "Unit")]
public sealed class SemiStructuredColumnConverterCultureTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(SemiStructuredColumnConverterTest.Types), MemberType = typeof(SemiStructuredColumnConverterTest))]
    public void NumbersAndDateTimeOfAnObjectStayConversionErrorsUnderGermanInEveryMode(SFDataType type)
    {
        const string Text = "{\n  \"a\": 1.5\n}";
        var name = type.ToString();
        var original = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow })
            {
                var converter = SemiStructuredColumnConverterTest.Load(type, mode, Text, SemiStructuredColumnConverterTest.EmptyObject);

                Assert.Equal(Text, converter.Get<string>(0));
                ConversionAssert.Fails(() => converter.Get<decimal>(0), name, typeof(decimal));
                ConversionAssert.Fails(() => converter.Get<double>(0), name, typeof(double));
                ConversionAssert.Fails(() => converter.Get<float>(0), name, typeof(float));
                ConversionAssert.Fails(() => converter.Get<int>(0), name, typeof(int));
                ConversionAssert.Fails(() => converter.Get<DateTime>(0), name, typeof(DateTime));
                ConversionAssert.Fails(() => converter.Get<DateTime>(1), name, typeof(DateTime));
            }
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }
}
