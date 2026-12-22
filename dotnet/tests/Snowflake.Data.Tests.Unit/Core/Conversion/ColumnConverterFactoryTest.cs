using System.Globalization;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class ColumnConverterFactoryTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("text")]
    [InlineData("TEXT")]
    public void TextColumnsGetTheTextConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<TextColumnConverter>(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("fixed", 0L, typeof(long))]
    [InlineData("FIXED", 2L, typeof(decimal))]
    public void FixedColumnsGetTheFixedConverter(string type, long scale, Type fieldType)
    {
        var converter = ColumnConverterFactory.Instance.Create(
            new ColumnMetadata { Name = "C1", Type = type, Scale = scale },
            ConversionOptions.Default);

        var fixedConverter = Assert.IsType<FixedColumnConverter>(converter);
        Assert.Equal(fieldType, fixedConverter.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("boolean", false, true)]
    [InlineData("BOOLEAN", false, false)]
    [InlineData("Boolean", true, false)]
    [InlineData("BOOLEAN", true, true)]
    public void BooleanColumnsGetTheBooleanConverterWithTheResultOptions(string type, bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), options);

        var boolean = Assert.IsType<BooleanColumnConverter>(converter);
        Assert.Equal(options, boolean.Options);
        Assert.Equal("BOOLEAN", boolean.SnowflakeType);
        Assert.Equal(typeof(bool), boolean.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("binary")]
    [InlineData("BINARY")]
    public void BinaryColumnsGetTheBinaryConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<BinaryColumnConverter>(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("object", typeof(SemiStructuredColumnConverter), "OBJECT", typeof(string))]
    [InlineData("text", typeof(TextColumnConverter), "TEXT", typeof(string))]
    [InlineData("binary", typeof(BinaryColumnConverter), "BINARY", typeof(byte[]))]
    public void GeographyColumnsGetTheConverterOfTheirOutputFormatType(string type, Type converterType, string snowflakeType, Type fieldType)
    {
        var column = UnitBatches.Column("C1", type);
        column.ExtColTypeName = "GEOGRAPHY";
        var options = new ConversionOptions(true, ResultShape.Arrow);

        var converter = ColumnConverterFactory.Instance.Create(column, options);

        Assert.IsType(converterType, converter);
        Assert.Equal(snowflakeType, converter.SnowflakeType);
        Assert.Equal(fieldType, converter.FieldType);
        Assert.Equal(options, converter.Options);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampNtzColumnsGetTheTimestampNtzConverter()
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.TimestampNtzColumn(scale: 3), ConversionOptions.Default);

        Assert.IsType<TimestampNtzColumnConverter>(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampNtzColumnsWithoutAScaleReadNanoseconds()
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", "timestamp_ntz"), ConversionOptions.Default);
        converter.Bind(UnitBatches.Int64(1_500_000_000L));

        Assert.Equal(new DateTime(1970, 1, 1, 0, 0, 1, 500, DateTimeKind.Unspecified), converter.Get<DateTime>(0));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampLtzColumnsGetTheTimestampLtzConverterInTheSessionTimeZone()
    {
        var options = ConversionOptions.Default with { SessionTimeZone = TimeZoneInfo.Utc };
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", "timestamp_ltz"), options);
        converter.Bind(UnitBatches.Int64(1_500_000_000L));

        Assert.IsType<TimestampLtzColumnConverter>(converter);
        Assert.Equal(new DateTimeOffset(1970, 1, 1, 0, 0, 1, 500, TimeSpan.Zero), converter.Get<DateTimeOffset>(0));
        Assert.Equal(TimeSpan.Zero, converter.Get<DateTimeOffset>(0).Offset);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampTzColumnsGetTheTimestampTzConverter()
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.TimestampTzColumn(scale: 3), ConversionOptions.Default);

        Assert.IsType<TimestampTzColumnConverter>(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimestampTzColumnsWithoutAScaleReadTheEpochStruct()
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", "timestamp_tz"), ConversionOptions.Default);
        converter.Bind(UnitBatches.TimestampTzEpochs((1L, 500_000_000, 1440)));

        Assert.Equal(new DateTimeOffset(1970, 1, 1, 0, 0, 1, 500, TimeSpan.Zero), converter.Get<DateTimeOffset>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("date")]
    [InlineData("DATE")]
    public void DateColumnsGetTheDateConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<DateColumnConverter>(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("time")]
    [InlineData("TIME")]
    public void TimeColumnsGetTheTimeConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(new ColumnMetadata { Name = "C1", Type = type, Scale = 3 }, ConversionOptions.Default);

        Assert.IsType<TimeColumnConverter>(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TimeColumnsWithoutAScaleReadNanoseconds()
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", "time"), ConversionOptions.Default);
        converter.Bind(UnitBatches.Int64(45_296_123_456_789));

        Assert.Equal(TimeSpan.Parse("12:34:56.1234567", CultureInfo.InvariantCulture), converter.Get<TimeSpan>(0));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("decfloat")]
    [InlineData("DECFLOAT")]
    public void DecfloatColumnsGetTheDecfloatConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<DecfloatColumnConverter>(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("real")]
    [InlineData("REAL")]
    public void RealColumnsGetTheRealConverter(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<RealColumnConverter>(converter);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("variant", false, true)]
    [InlineData("VARIANT", false, false)]
    [InlineData("Variant", true, false)]
    [InlineData("VARIANT", true, true)]
    public void VariantColumnsGetTheSemiStructuredConverterWithTheResultOptions(string type, bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), options);

        var variant = Assert.IsType<SemiStructuredColumnConverter>(converter);
        Assert.Equal(options, variant.Options);
        Assert.Equal("VARIANT", variant.SnowflakeType);
        Assert.Equal(typeof(string), variant.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("object", false, true)]
    [InlineData("OBJECT", false, false)]
    [InlineData("Object", true, false)]
    [InlineData("OBJECT", true, true)]
    public void ObjectColumnsWithoutFieldsGetTheSemiStructuredConverterWithTheResultOptions(string type, bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), options);

        var semiStructured = Assert.IsType<SemiStructuredColumnConverter>(converter);
        Assert.Equal(options, semiStructured.Options);
        Assert.Equal("OBJECT", semiStructured.SnowflakeType);
        Assert.Equal(typeof(string), semiStructured.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false, true)]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void FileColumnsGetTheObjectSemiStructuredConverterWithTheResultOptions(bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);
        var column = UnitBatches.Column("C1", "object");
        column.ExtColTypeName = "FILE";

        var converter = ColumnConverterFactory.Instance.Create(column, options);

        var semiStructured = Assert.IsType<SemiStructuredColumnConverter>(converter);
        Assert.Equal(options, semiStructured.Options);
        Assert.Equal("OBJECT", semiStructured.SnowflakeType);
        Assert.Equal(typeof(string), semiStructured.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StructuredObjectColumnsWithFieldsGetTheStub()
    {
        var column = UnitBatches.Column("C1", "object");
        column.Fields.Add(UnitBatches.Column("A", "fixed"));

        var converter = ColumnConverterFactory.Instance.Create(column, ConversionOptions.Default);

        var stub = Assert.IsType<NotImplementedColumnConverter>(converter);
        Assert.Equal("OBJECT", stub.SnowflakeType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("array", false, true)]
    [InlineData("ARRAY", false, false)]
    [InlineData("Array", true, false)]
    [InlineData("ARRAY", true, true)]
    public void ArrayColumnsWithoutFieldsGetTheSemiStructuredConverterWithTheResultOptions(string type, bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), options);

        var semiStructured = Assert.IsType<SemiStructuredColumnConverter>(converter);
        Assert.Equal(options, semiStructured.Options);
        Assert.Equal("ARRAY", semiStructured.SnowflakeType);
        Assert.Equal(typeof(string), semiStructured.FieldType);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void StructuredArrayColumnsWithFieldsGetTheStub()
    {
        var column = UnitBatches.Column("C1", "array");
        column.Fields.Add(UnitBatches.Column("", "fixed"));

        var converter = ColumnConverterFactory.Instance.Create(column, ConversionOptions.Default);

        var stub = Assert.IsType<NotImplementedColumnConverter>(converter);
        Assert.Equal("ARRAY", stub.SnowflakeType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("object", typeof(SemiStructuredColumnConverter), "OBJECT", typeof(string))]
    [InlineData("text", typeof(TextColumnConverter), "TEXT", typeof(string))]
    [InlineData("binary", typeof(BinaryColumnConverter), "BINARY", typeof(byte[]))]
    public void GeometryColumnsGetTheConverterOfTheirOutputFormatType(string type, Type converterType, string snowflakeType, Type fieldType)
    {
        var column = UnitBatches.Column("C1", type);
        column.ExtColTypeName = "GEOMETRY";

        var converter = ColumnConverterFactory.Instance.Create(column, ConversionOptions.Default);

        Assert.IsType(converterType, converter);
        Assert.Equal(snowflakeType, converter.SnowflakeType);
        Assert.Equal(fieldType, converter.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("vector", false, true)]
    [InlineData("VECTOR", true, false)]
    public void VectorColumnsGetTheVectorConverterWithTheResultOptions(string type, bool old, bool arrow)
    {
        var options = new ConversionOptions(old, arrow ? ResultShape.Arrow : ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), options);

        var vector = Assert.IsType<VectorColumnConverter>(converter);
        Assert.Equal(options, vector.Options);
        Assert.Equal("VECTOR", vector.SnowflakeType);
        Assert.Equal(typeof(string), vector.FieldType);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("geography")]
    [InlineData("a_type_the_driver_has_never_seen")]
    public void EveryOtherTypeGetsTheStub(string type)
    {
        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.Column("C1", type), ConversionOptions.Default);

        Assert.IsType<NotImplementedColumnConverter>(converter);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EachCallCreatesItsOwnConverter()
    {
        var column = UnitBatches.TextColumn();

        Assert.NotSame(
            ColumnConverterFactory.Instance.Create(column, ConversionOptions.Default),
            ColumnConverterFactory.Instance.Create(column, ConversionOptions.Default));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CreatePassesTheOptionsToTheConverter()
    {
        var options = new ConversionOptions(true, ResultShape.Json);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.TextColumn(), options);

        Assert.Equal(options, converter.Options);
        Assert.Equal(ConversionMode.OldJson, converter.Options.Mode);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true)]
    [InlineData(false)]
    public void CreatePassesTheNumberOverflowOptionToTheFixedConverter(bool numberOverflowAsString)
    {
        var options = new ConversionOptions(false, ResultShape.Arrow, NumberOverflowAsString: numberOverflowAsString);

        var converter = ColumnConverterFactory.Instance.Create(UnitBatches.FixedColumn(), options);

        Assert.IsType<FixedColumnConverter>(converter);
        Assert.Equal(options, converter.Options);
        Assert.Equal(numberOverflowAsString, converter.Options.NumberOverflowAsString);
        Assert.Equal(ConversionMode.Default, converter.Options.Mode);
    }
}
