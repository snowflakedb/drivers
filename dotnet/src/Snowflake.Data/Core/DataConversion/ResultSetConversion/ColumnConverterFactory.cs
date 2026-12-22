using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Picks the converter for a column's Snowflake type. A type without one gets a
/// <see cref="NotImplementedColumnConverter"/>.
/// </summary>
internal sealed class ColumnConverterFactory : IColumnConverterFactory
{
    private const long TimeDefaultScale = 9;

    /// <summary>The shared stateless instance.</summary>
    internal static IColumnConverterFactory Instance { get; } = new ColumnConverterFactory();

    public ColumnConverter Create(ColumnMetadata column, ConversionOptions options)
    {
        if (!SnowflakeTypes.TryParse(column.Type, out var type))
            return new NotImplementedColumnConverter(column.Type.ToUpperInvariant(), options);

        return type switch
        {
            SFDataType.TEXT => new TextColumnConverter(options),
            SFDataType.BINARY => new BinaryColumnConverter(options),
            SFDataType.FIXED => new FixedColumnConverter(column.Scale, options),
            SFDataType.TIMESTAMP_NTZ => new TimestampNtzColumnConverter(
                column.HasScale ? column.Scale : EpochTimestampArray.MaxScale, options),
            SFDataType.TIMESTAMP_LTZ => new TimestampLtzColumnConverter(
                column.HasScale ? column.Scale : EpochTimestampArray.MaxScale, options),
            SFDataType.TIMESTAMP_TZ => new TimestampTzColumnConverter(
                column.HasScale ? column.Scale : EpochTimestampArray.MaxScale, options),
            SFDataType.DATE => new DateColumnConverter(options),
            SFDataType.REAL => new RealColumnConverter(options),
            SFDataType.TIME => new TimeColumnConverter(column.HasScale ? column.Scale : TimeDefaultScale, options),
            SFDataType.BOOLEAN => new BooleanColumnConverter(options),
            SFDataType.DECFLOAT => new DecfloatColumnConverter(options),
            SFDataType.VARIANT => new SemiStructuredColumnConverter(SFDataType.VARIANT, options),
            SFDataType.OBJECT when !column.HasNestedFields() => new SemiStructuredColumnConverter(SFDataType.OBJECT, options),
            SFDataType.ARRAY when !column.HasNestedFields() => new SemiStructuredColumnConverter(SFDataType.ARRAY, options),
            SFDataType.VECTOR => new VectorColumnConverter(options),
            _ => new NotImplementedColumnConverter(column.Type.ToUpperInvariant(), options)
        };
    }
}
