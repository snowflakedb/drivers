using System.Globalization;
using System.Text;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class SemiStructuredColumnConverterTest
{
    private static readonly SFDataType[] SemiStructuredTypes = [SFDataType.VARIANT, SFDataType.OBJECT, SFDataType.ARRAY];
    private static readonly ConversionMode[] Modes = [ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow];

    private static readonly Samples ObjectSamples = new(
        Open: '{',
        Close: '}',
        Pretty: "{\n  \"a\": 1,\n  \"b\": \"x\"\n}",
        Empty: "{}",
        Nested: "{\n  \"outer\": {\n    \"inner\": [\n      1,\n      2\n    ]\n  }\n}",
        Unicode: "{\n  \"zażółć\": \"gęślą\"\n}",
        NullValue: "{\n  \"a\": null\n}",
        Emoji: "{\"😀\":\"ż\"}",
        Short: "{\"a\":\"x\"}",
        Decimal: "{\n  \"a\": 1.5\n}");

    private static readonly Samples ArraySamples = new(
        Open: '[',
        Close: ']',
        Pretty: "[\n  1,\n  2,\n  3\n]",
        Empty: "[]",
        Nested: "[\n  [\n    1,\n    2\n  ],\n  [\n    3\n  ]\n]",
        Unicode: "[\n  \"zażółć\",\n  \"gęślą\"\n]",
        NullValue: "[\n  1,\n  undefined,\n  3\n]",
        Emoji: "[\"😀\",\"ż\"]",
        Short: "[1,\"ab\"]",
        Decimal: "[\n  1.5\n]");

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

    public static TheoryData<SFDataType, string> TypesAndTexts
    {
        get
        {
            var data = new TheoryData<SFDataType, string>();
            foreach (var type in SemiStructuredTypes)
            {
                var samples = SamplesOf(type);
                foreach (var text in new[] { samples.Pretty, samples.Empty, samples.Nested, samples.Unicode, samples.NullValue })
                    data.Add(type, text);
            }

            return data;
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void ValueStringAndObjectAreTheJsonTextInEveryMode(SFDataType type)
    {
        var s = SamplesOf(type);
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, s.Pretty, s.Empty, s.Nested, s.Unicode, s.NullValue);

            Assert.Equal(typeof(string), converter.FieldType);
            Assert.Equal(s.Pretty, Assert.IsType<string>(converter.GetValue(0)));
            Assert.Equal(s.Pretty, converter.Get<string>(0));
            Assert.Equal(s.Pretty, converter.Get<object>(0));
            Assert.Equal(s.Empty, converter.GetValue(1));
            Assert.Equal(s.Empty, converter.Get<string>(1));
            Assert.Equal(s.Nested, converter.Get<string>(2));
            Assert.Equal(s.Unicode, converter.Get<string>(3));
            Assert.False(converter.IsNull(4));
            Assert.Equal(s.NullValue, converter.GetValue(4));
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
    [MemberData(nameof(TypesAndTexts))]
    public void CharIsAConversionErrorInDefaultModeAndTheFirstCharacterInOldMode(SFDataType type, string text)
    {
        ConversionAssert.Fails(() => Load(type, ConversionMode.Default, text).Get<char>(0), type.ToString(), typeof(char));

        Assert.Equal(text[0], Load(type, ConversionMode.OldJson, text).Get<char>(0));
        Assert.Equal(text[0], Load(type, ConversionMode.OldArrow, text).Get<char>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndTexts))]
    public void OldJsonBooleanIsFalseBecauseTheFirstCharacterIsAnOpeningDelimiter(SFDataType type, string text)
    {
        Assert.False(Load(type, ConversionMode.OldJson, text).Get<bool>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndTexts))]
    public void DefaultAndOldArrowBooleanAreConversionErrors(SFDataType type, string text)
    {
        foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldArrow })
            ConversionAssert.Fails(() => Load(type, mode, text).Get<bool>(0), type.ToString(), typeof(bool));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(TypesAndTexts))]
    public void NumbersAreConversionErrorsInEveryMode(SFDataType type, string text)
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
    [MemberData(nameof(TypesAndTexts))]
    public void GuidDateTimeAndTimeSpanAreConversionErrorsInEveryMode(SFDataType type, string text)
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
        var text = SamplesOf(type).Unicode;
        var firstNonAscii = text.IndexOf('ż');
        var utf8 = Encoding.UTF8.GetBytes(text);
        var ascii = Encoding.ASCII.GetBytes(text);
        Assert.Contains((byte)'?', ascii);

        foreach (var (mode, expected) in new[] { (ConversionMode.Default, utf8), (ConversionMode.OldJson, utf8), (ConversionMode.OldArrow, ascii) })
        {
            var converter = Load(type, mode, text);
            var window = new byte[2];

            Assert.Equal(expected.Length, converter.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(expected, ReadBytes(converter, 0));
            Assert.Equal(2, converter.GetBytes(0, firstNonAscii + 1, window, 0, 2));
            Assert.Equal(expected.Skip(firstNonAscii + 1).Take(2).ToArray(), window);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void CharsAreTheJsonTextInUtf16UnitsInEveryMode(SFDataType type)
    {
        var s = SamplesOf(type);
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, s.Emoji, s.Unicode);
            var buffer = new char[s.Unicode.Length];

            Assert.Equal(s.Emoji.Length, converter.GetChars(0, 0, null, 0, 0));
            Assert.Equal(s.Unicode.Length, converter.GetChars(1, 0, null, 0, 0));
            Assert.Equal(s.Unicode.Length, converter.GetChars(1, 0, buffer, 0, buffer.Length));
            Assert.Equal(s.Unicode, new string(buffer));
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void EmptyContainerCopiesTheTwoDelimiters(SFDataType type)
    {
        var s = SamplesOf(type);
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, s.Empty);
            var chars = new char[2];
            var bytes = new byte[2];

            Assert.Equal(2, converter.GetChars(0, 0, null, 0, 0));
            Assert.Equal(2, converter.GetChars(0, 0, chars, 0, 2));
            Assert.Equal([s.Open, s.Close], chars);
            Assert.Equal(2, converter.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(2, converter.GetBytes(0, 0, bytes, 0, 2));
            Assert.Equal(Encoding.ASCII.GetBytes(s.Empty), bytes);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void CopiesReportTheLengthForANullBufferAndCopyFromTheOffsetInEveryMode(SFDataType type)
    {
        var text = SamplesOf(type).Short;
        var ascii = Encoding.ASCII.GetBytes(text);
        var last = text.Length - 1;
        foreach (var mode in Modes)
        {
            var converter = Load(type, mode, text);
            var chars = new char[4];
            var bytes = new byte[4];

            Assert.Equal(text.Length, converter.GetChars(0, 0, null, 0, 0));
            Assert.Equal(text.Length, converter.GetChars(0, 100, null, 0, 0));
            Assert.Equal(3, converter.GetChars(0, 1, chars, 1, 3));
            Assert.Equal(['\0', text[1], text[2], text[3]], chars);
            Assert.Equal(4, converter.GetChars(0, 4, chars, 0, 4));
            Assert.Equal(text.ToCharArray(4, 4), chars);
            Assert.Equal(1, converter.GetChars(0, last, chars, 0, 4));
            Assert.Equal(text[last], chars[0]);
            Assert.Equal(0, converter.GetChars(0, text.Length, chars, 0, 4));
            Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetChars(0, text.Length + 1, chars, 0, 4)).ParamName);

            Assert.Equal(text.Length, converter.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(text.Length, converter.GetBytes(0, 100, null, 0, 0));
            Assert.Equal(3, converter.GetBytes(0, 1, bytes, 1, 3));
            Assert.Equal([0, ascii[1], ascii[2], ascii[3]], bytes);
            Assert.Equal(4, converter.GetBytes(0, 4, bytes, 0, 4));
            Assert.Equal(ascii.Skip(4).Take(4).ToArray(), bytes);
            Assert.Equal(1, converter.GetBytes(0, last, bytes, 0, 4));
            Assert.Equal(ascii[last], bytes[0]);
            Assert.Equal(0, converter.GetBytes(0, text.Length, bytes, 0, 4));
            Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => converter.GetBytes(0, text.Length + 1, bytes, 0, 4)).ParamName);
        }
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void SlicedBatchIsReadFromItsOffset(SFDataType type)
    {
        var s = SamplesOf(type);
        var converter = new SemiStructuredColumnConverter(type, ConversionOptions.Default);
        converter.Bind(UnitBatches.Strings(s.Empty, s.Nested, null, s.Pretty, s.Unicode, s.Empty).Slice(2, 3));

        Assert.True(converter.IsNull(0));
        Assert.Same(DBNull.Value, converter.GetValue(0));
        Assert.Equal(s.Pretty, converter.Get<string>(1));
        Assert.Equal(s.Unicode, converter.GetValue(2));
        Assert.Equal(s.Unicode.Length, converter.GetChars(2, 0, null, 0, 0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void RebindReadsTheNextBatchAndDropsTheCachedText(SFDataType type)
    {
        var s = SamplesOf(type);
        var converter = Load(type, ConversionMode.Default, s.Pretty);
        Assert.Equal(s.Pretty, converter.Get<string>(0));
        Assert.Equal(s.Pretty.Length, converter.GetBytes(0, 0, null, 0, 0));

        converter.Bind(UnitBatches.Strings(s.Empty));

        Assert.Equal(s.Empty, converter.Get<string>(0));
        Assert.Equal(2, converter.GetBytes(0, 0, null, 0, 0));

        converter.Bind(UnitBatches.Strings([null]));

        Assert.Same(DBNull.Value, converter.GetValue(0));
        ConversionAssert.FailsForNull(() => converter.Get<char>(0), type.ToString(), typeof(char));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(Types))]
    public void UnbindDropsTheBatch(SFDataType type)
    {
        var converter = Load(type, ConversionMode.Default, SamplesOf(type).Pretty);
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
        var converter = Load(type, ConversionMode.Default, SamplesOf(type).Pretty);

        var exception = Assert.Throws<SnowflakeDriverException>(() => converter.Bind(UnitBatches.Int64(1)));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal($"Unexpected Arrow type int64 for a {type} column.", Assert.Single(exception.Args));
        Assert.True(converter.IsNull(0));
    }

    internal static Samples SamplesOf(SFDataType type) => type == SFDataType.ARRAY ? ArraySamples : ObjectSamples;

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

    internal sealed record Samples(
        char Open,
        char Close,
        string Pretty,
        string Empty,
        string Nested,
        string Unicode,
        string NullValue,
        string Emoji,
        string Short,
        string Decimal);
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
    public void NumbersAndDateTimeStayConversionErrorsUnderGermanInEveryMode(SFDataType type)
    {
        var samples = SemiStructuredColumnConverterTest.SamplesOf(type);
        var name = type.ToString();
        var original = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            foreach (var mode in new[] { ConversionMode.Default, ConversionMode.OldJson, ConversionMode.OldArrow })
            {
                var converter = SemiStructuredColumnConverterTest.Load(type, mode, samples.Decimal, samples.Empty);

                Assert.Equal(samples.Decimal, converter.Get<string>(0));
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
