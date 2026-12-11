using System.Globalization;
using System.Text;
using Apache.Arrow;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class ColumnConverterTest
{
    private readonly SampleTextConverter _converter = new(ConversionOptions.Default);

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharRequiresExactlyOneUtf16Unit()
    {
        _converter.Bind(UnitBatches.Strings("x", "xyz", "😀", string.Empty));

        Assert.Equal('x', _converter.Get<char>(0));
        ConversionAssert.Fails(() => _converter.Get<char>(1), "SAMPLE", typeof(char));
        ConversionAssert.Fails(() => _converter.Get<char>(2), "SAMPLE", typeof(char));
        ConversionAssert.Fails(() => _converter.Get<char>(3), "SAMPLE", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldCharReturnsTheFirstUnitAndEmptyTextIsAConversionError()
    {
        var converter = new SampleTextConverter(new ConversionOptions(true, ResultShape.Json));
        converter.Bind(UnitBatches.Strings("xyz", "😀", string.Empty));

        Assert.Equal('x', converter.Get<char>(0));
        Assert.Equal('\uD83D', converter.Get<char>(1));
        ConversionAssert.Fails(() => converter.Get<char>(2), "SAMPLE", typeof(char));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FloatingParsersUseTheInvariantCultureAndRejectEmptyText()
    {
        var original = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        try
        {
            _converter.Bind(UnitBatches.Strings("1.25", "1e39", string.Empty));

            Assert.Equal(1.25d, _converter.Get<double>(0));
            Assert.Equal(1.25f, _converter.Get<float>(0));
            Assert.True(_converter.Get<double>(1) > float.MaxValue);
            ConversionAssert.Fails(() => _converter.Get<float>(1), "SAMPLE", typeof(float));
            ConversionAssert.Fails(() => _converter.Get<double>(2), "SAMPLE", typeof(double));
            ConversionAssert.Fails(() => _converter.Get<float>(2), "SAMPLE", typeof(float));
        }
        finally
        {
            CultureInfo.CurrentCulture = original;
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void GuidParserAcceptsAGuidAndRejectsOtherText()
    {
        var guid = Guid.Parse("4b7e2c0e-8f3a-4d55-9b1e-2a6c7d8e9f01");
        _converter.Bind(UnitBatches.Strings(guid.ToString(), "not-a-guid", string.Empty));

        Assert.Equal(guid, _converter.Get<Guid>(0));
        ConversionAssert.Fails(() => _converter.Get<Guid>(1), "SAMPLE", typeof(Guid));
        ConversionAssert.Fails(() => _converter.Get<Guid>(2), "SAMPLE", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullIsANullStringAndAConversionErrorForTheOtherTypedGetters()
    {
        _converter.Bind(UnitBatches.Strings([null]));

        Assert.Null(_converter.Get<string>(0));
        ConversionAssert.FailsForNull(() => _converter.Get<char>(0), "SAMPLE", typeof(char));
        ConversionAssert.FailsForNull(() => _converter.Get<double>(0), "SAMPLE", typeof(double));
        ConversionAssert.FailsForNull(() => _converter.Get<float>(0), "SAMPLE", typeof(float));
        ConversionAssert.FailsForNull(() => _converter.Get<Guid>(0), "SAMPLE", typeof(Guid));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CopiesOfNullAreConversionErrors()
    {
        _converter.Bind(UnitBatches.Strings([null]));

        ConversionAssert.FailsForNull(() => _converter.GetChars(0, 0, null, 0, 0), "SAMPLE", typeof(char[]));
        ConversionAssert.FailsForNull(() => _converter.GetBytes(0, 0, null, 0, 0), "SAMPLE", typeof(byte[]));
        ConversionAssert.FailsForNull(() => _converter.Get<char>(0), "SAMPLE", typeof(char));
        Assert.Equal(0, _converter.Reads);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowNullCopiesCopyNothingAndOldJsonNullCopiesFail()
    {
        var json = new SampleTextConverter(new ConversionOptions(true, ResultShape.Json));
        json.Bind(UnitBatches.Strings([null]));
        ConversionAssert.FailsForNull(() => json.Get<char>(0), "SAMPLE", typeof(char));
        ConversionAssert.FailsForNull(() => json.GetChars(0, 0, null, 0, 0), "SAMPLE", typeof(char[]));
        ConversionAssert.FailsForNull(() => json.GetBytes(0, 0, new byte[1], 0, 1), "SAMPLE", typeof(byte[]));

        var arrow = new SampleTextConverter(new ConversionOptions(true, ResultShape.Arrow));
        arrow.Bind(UnitBatches.Strings([null]));
        ConversionAssert.FailsForNull(() => arrow.Get<char>(0), "SAMPLE", typeof(char));
        Assert.Equal(0, arrow.GetChars(0, 0, null, 0, 0));
        Assert.Equal(0, arrow.GetBytes(0, 0, new byte[1], 0, 1));
        Assert.Throws<ArgumentException>(() => arrow.GetBytes(0, 1, new byte[1], 0, 1));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldArrowBytesReplaceCharactersOutsideAscii()
    {
        var arrow = new SampleTextConverter(new ConversionOptions(true, ResultShape.Arrow));
        arrow.Bind(UnitBatches.Strings("zażółć"));
        var expected = Encoding.ASCII.GetBytes("zażółć");
        var copied = new byte[expected.Length];

        Assert.Equal(expected.Length, arrow.GetBytes(0, 0, copied, 0, copied.Length));
        Assert.Equal(expected, copied);

        var json = new SampleTextConverter(new ConversionOptions(true, ResultShape.Json));
        json.Bind(UnitBatches.Strings("zażółć"));
        Assert.Equal(Encoding.UTF8.GetBytes("zażółć"), Bytes(json));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, false, false, false, false)]
    [InlineData(false, true, false, false, false)]
    [InlineData(true, false, true, true, false)]
    [InlineData(true, true, true, false, true)]
    public void OldChecksFollowTheFlagAndIgnoreTheFormatWhenItIsOff(
        bool oldConversions, bool arrow, bool old, bool oldJson, bool oldArrow)
    {
        var probe = new ModeProbe(new ConversionOptions(oldConversions, arrow ? ResultShape.Arrow : ResultShape.Json));

        Assert.Equal((old, oldJson, oldArrow), probe.Checks);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OldModeReturnsInfinityForFiniteTextOutsideTheFloatRange()
    {
        var old = new SampleTextConverter(new ConversionOptions(true, ResultShape.Arrow));
        old.Bind(UnitBatches.Strings("1e39", "NaN", "Infinity"));

        Assert.True(float.IsPositiveInfinity(old.Get<float>(0)));
        Assert.True(float.IsNaN(old.Get<float>(1)));
        Assert.True(float.IsPositiveInfinity(old.Get<float>(2)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void IsDbNullReportsTheNullBitmap()
    {
        _converter.Bind(UnitBatches.Strings("a", null));

        Assert.False(_converter.IsDbNull(0));
        Assert.True(_converter.IsDbNull(1));
        Assert.Equal(_converter.IsNull(0), _converter.IsDbNull(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharsCopyTheTextAndBytesAreItsUtf8()
    {
        _converter.Bind(UnitBatches.Strings("zażółć", "abcdef"));
        var chars = new char[8];
        var bytes = Encoding.UTF8.GetBytes("zażółć");

        Assert.Equal(6, _converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal(2, _converter.GetChars(1, 1, chars, 1, 2));
        Assert.Equal('\0', chars[0]);
        Assert.Equal('b', chars[1]);
        Assert.Equal('c', chars[2]);
        Assert.Equal(0, _converter.GetChars(1, 6, chars, 0, 1));
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => _converter.GetChars(1, 7, chars, 0, 1)).ParamName);
        Assert.Equal(6, _converter.GetChars(1, 99, null, 0, 0));
        _converter.Reads = 0;
        _converter.GetBytes(0, 0, null, 0, 0);
        _converter.GetBytes(0, 1, new byte[4], 0, 2);
        _converter.GetChars(0, 0, null, 0, 0);
        Assert.Equal(1, _converter.Reads);

        Assert.Equal(bytes.Length, _converter.GetBytes(0, 0, null, 0, 0));
        var copied = new byte[bytes.Length];
        Assert.Equal(bytes.Length, _converter.GetBytes(0, 0, copied, 0, copied.Length));
        Assert.Equal(bytes, copied);
        Assert.Equal(bytes.Length, _converter.GetBytes(0, 0, null, 0, 0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RebindingDropsTheCachedText()
    {
        _converter.Bind(UnitBatches.Strings("abc"));
        Assert.Equal(3, _converter.GetChars(0, 0, null, 0, 0));

        _converter.Bind(UnitBatches.Strings("z"));

        Assert.Equal(1, _converter.GetChars(0, 0, null, 0, 0));
        Assert.Equal("z", _converter.Get<string>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AColumnWithoutTextRejectsCopiesOfAValueAndOfNull()
    {
        var converter = new NoTextConverter(ConversionOptions.Default);
        converter.Bind(UnitBatches.Int64(1, null));

        ConversionAssert.Fails(() => converter.GetChars(0, 0, null, 0, 0), "NUM", typeof(char[]));
        ConversionAssert.Fails(() => converter.GetBytes(0, 0, null, 0, 0), "NUM", typeof(byte[]));
        ConversionAssert.FailsForNull(() => converter.GetBytes(1, 0, null, 0, 0), "NUM", typeof(byte[]));
        ConversionAssert.FailsForNull(() => converter.GetChars(1, 0, null, 0, 0), "NUM", typeof(char[]));
    }

    private static byte[] Bytes(ColumnConverter converter)
    {
        var length = (int)converter.GetBytes(0, 0, null, 0, 0);
        var buffer = new byte[length];
        converter.GetBytes(0, 0, buffer, 0, length);
        return buffer;
    }

    private sealed class SampleTextConverter :
        ColumnConverter,
        IValueReader<string>,
        IValueReader<char>,
        IValueReader<double>,
        IValueReader<float>,
        IValueReader<Guid>
    {
        private StringArray? _strings;

        internal SampleTextConverter(ConversionOptions options)
            : base("SAMPLE", options)
        {
        }

        internal int Reads { get; set; }

        internal override Type FieldType => typeof(string);

        string? IValueReader<string>.Read(int row) => TextOrNull(row);

        char IValueReader<char>.Read(int row) => TextAsChar(row);

        double IValueReader<double>.Read(int row) => TextAsDouble(row);

        float IValueReader<float>.Read(int row) => TextAsSingle(row);

        Guid IValueReader<Guid>.Read(int row) => TextAsGuid(row);

        protected override string? Text(int row)
        {
            Reads++;
            return _strings!.GetString(row);
        }

        protected override void OnBind(IArrowArray array) =>
            _strings = array as StringArray ?? throw UnexpectedArrowType(array);

        protected override void OnUnbind() => _strings = null;

        protected override object GetNonNullValue(int row) => ReadText(row, typeof(string));
    }

    private sealed class ModeProbe : ColumnConverter
    {
        internal ModeProbe(ConversionOptions options)
            : base("PROBE", options)
        {
        }

        internal override Type FieldType => typeof(int);

        internal (bool Old, bool OldJson, bool OldArrow) Checks => (IsOld, IsOldJson, IsOldArrow);

        protected override void OnBind(IArrowArray array)
        {
        }

        protected override object GetNonNullValue(int row) => 0;
    }

    private sealed class NoTextConverter : ColumnConverter
    {
        internal NoTextConverter(ConversionOptions options)
            : base("NUM", options)
        {
        }

        internal override Type FieldType => typeof(int);

        protected override void OnBind(IArrowArray array)
        {
        }

        protected override object GetNonNullValue(int row) => 0;
    }
}
