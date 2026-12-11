package net.snowflake.client.internal.core.arrow.converters;

import java.util.Map;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.core.arrow.vector.Column;
import net.snowflake.client.internal.core.arrow.vector.Column.Field;
import net.snowflake.client.internal.core.arrow.vector.Column.PhysicalKind;
import net.snowflake.client.internal.util.SnowflakeColumnTypes;

public final class ArrowVectorConverterUtil {
  private ArrowVectorConverterUtil() {}

  public static SnowflakeType getSnowflakeTypeFromFieldMetadata(Field field) {
    Map<String, String> customMeta = field.getMetadata();
    if (customMeta != null && customMeta.containsKey("logicalType")) {
      return SnowflakeColumnTypes.fromStringOrNull(customMeta.get("logicalType"));
    }
    return null;
  }

  /** Read the {@code scale} from an Arrow field's metadata, defaulting to 0 when absent. */
  private static int getScaleFromFieldMetadata(Column vector) {
    String scaleStr = vector.getField().getMetadata().get("scale");
    return scaleStr == null ? 0 : Integer.parseInt(scaleStr);
  }

  /**
   * Given an arrow vector (a single column in a single record batch), return an arrow vector
   * converter. Converter is built on top of arrow vector, so arrow data can be converted back to
   * java data.
   */
  public static ArrowVectorConverter initConverter(
      Column vector, DataConversionContext context, int idx) {
    PhysicalKind type = vector.physicalKind();
    if (type == PhysicalKind.FLOAT32) {
      throw new SFSQLException(
          ErrorCode.INTERNAL_ERROR,
          "JDBC driver internal error: Unexpected Arrow Field for FLOAT32.");
    }
    SnowflakeType st = getSnowflakeTypeFromFieldMetadata(vector.getField());

    if (type == PhysicalKind.DECIMAL128) {
      return new DecimalToScaledFixedConverter(vector, idx, context);
    }

    if (st != null) {
      switch (st) {
        case ANY:
        case CHAR:
        case TEXT:
        case VARIANT:
          return new VarCharConverter(vector, idx, context);

        case BINARY:
          return new VarBinaryToBinaryConverter(vector, idx, context);

        case BOOLEAN:
          return new BitToBooleanConverter(vector, idx, context);

        case DATE:
          return new DateConverter(vector, idx, context);

        case FIXED:
          int sfScale = getScaleFromFieldMetadata(vector);
          switch (type) {
            case INT8:
              if (sfScale == 0) {
                return new TinyIntToFixedConverter(vector, idx, context);
              }
              return new TinyIntToScaledFixedConverter(vector, idx, context, sfScale);
            case INT16:
              if (sfScale == 0) {
                return new SmallIntToFixedConverter(vector, idx, context);
              }
              return new SmallIntToScaledFixedConverter(vector, idx, context, sfScale);
            case INT32:
              if (sfScale == 0) {
                return new IntToFixedConverter(vector, idx, context);
              }
              return new IntToScaledFixedConverter(vector, idx, context, sfScale);
            case INT64:
              if (sfScale == 0) {
                return new BigIntToFixedConverter(vector, idx, context);
              }
              return new BigIntToScaledFixedConverter(vector, idx, context, sfScale);
            default:
              break;
          }
          break;

        case DECFLOAT:
          return new DecfloatToDecimalConverter(vector, idx, context);

        case IPADDRESS:
          return new IpAddressConverter(vector, idx, context);

        case INTERVAL_YEAR_MONTH:
          // The interval is a signed total-months integer; the physical width (SB2/SB4/SB8) is
          // resolved by the converter itself from the concrete vector type.
          return new IntervalYearMonthToPeriodConverter(vector, idx, context);

        case INTERVAL_DAY_TIME:
          // The interval is a signed total-nanoseconds Int64.
          return new IntervalDayTimeToDurationConverter(vector, idx, context);

        case REAL:
          return new DoubleToRealConverter(vector, idx, context);

        case TIME:
          int timeScale = getScaleFromFieldMetadata(vector);
          switch (type) {
            case INT32:
            case INT64:
              return new TimeConverter(vector, idx, context, timeScale);
            default:
              throw new SFSQLException("Unsupported Arrow physical type for TIME: " + type);
          }

        case VECTOR:
          if (type != PhysicalKind.FIXED_SIZE_LIST) {
            throw new SFSQLException("Unsupported Arrow physical type for VECTOR: " + type);
          }
          return new VectorTypeConverter(vector, idx, context);

          // Structured types (MAP/ARRAY/OBJECT) currently fall back to string rendering, matching
          // legacy snowflake-jdbc's VarCharConverter fallback when the column is not materialized
          // as
          // a native complex Arrow vector. Once the universal driver materializes these as complex
          // vectors, dispatch to a dedicated converter (guarded by the vector type, as legacy
          // does):
          //   MAP    -> MapConverter    for MapVector    (else VarCharConverter)
          //   ARRAY  -> ArrayConverter  for ListVector   (else VarCharConverter)
          //   OBJECT -> StructConverter for StructVector (else VarCharConverter)
          // TODO(SNOW-2881790): implement the dedicated MAP/ARRAY/OBJECT converters above.
        case MAP:
        case ARRAY:
        case OBJECT:
          return new VarCharConverter(vector, idx, context);

        case TIMESTAMP:
          // A bare TIMESTAMP column is resolved to a concrete type by
          // CLIENT_TIMESTAMP_TYPE_MAPPING, which only ever maps to NTZ or LTZ (never TZ).
          // Result-set Arrow metadata normally carries the concrete logical type, so this is
          // defensive.
          SnowflakeType mappedType =
              SnowflakeColumnTypes.fromStringOrNull(context.getTimestampMappedType());
          if (mappedType == SnowflakeType.TIMESTAMP_LTZ) {
            return initTimestampLtzConverter(vector, context, idx);
          }
          if (mappedType != SnowflakeType.TIMESTAMP_NTZ) {
            throw new SFSQLException(
                "Unsupported TIMESTAMP mapping for bare TIMESTAMP: "
                    + context.getTimestampMappedType());
          }
          // fall through: mapped to NTZ
        case TIMESTAMP_NTZ:
          int ntzScale = getScaleFromFieldMetadata(vector);
          // Select by struct child count, mirroring snowflake-jdbc: no children (compact Int64) vs.
          // a two-field {epoch, fraction} struct.
          if (vector.getField().getChildren().isEmpty()) {
            return new BigIntToTimestampNTZConverter(vector, idx, context, ntzScale);
          } else if (vector.getField().getChildren().size() == 2) {
            return new TwoFieldStructToTimestampNTZConverter(vector, idx, context, ntzScale);
          }
          throw new SFSQLException(
              "Unsupported Arrow physical layout for TIMESTAMP_NTZ: "
                  + vector.getField().getChildren().size()
                  + " struct children");

        case TIMESTAMP_LTZ:
          return initTimestampLtzConverter(vector, context, idx);

        case TIMESTAMP_TZ:
          return initTimestampTzConverter(vector, context, idx);

        default:
          throw new SFSQLException("Unsupported Arrow logical type: " + st.name());
      }
    }

    throw new SFSQLException("Unsupported Arrow field type: " + type);
  }

  /**
   * Build the {@code TIMESTAMP_LTZ} converter for {@code vector}, selecting by struct child count
   * (no children → compact {@code Int64}; two children → {@code {epoch, fraction}} struct),
   * mirroring snowflake-jdbc. Shared by the {@code TIMESTAMP_LTZ} case and the bare-{@code
   * TIMESTAMP} fall-through when {@code CLIENT_TIMESTAMP_TYPE_MAPPING} resolves to LTZ.
   */
  private static ArrowVectorConverter initTimestampLtzConverter(
      Column vector, DataConversionContext context, int idx) {
    int scale = getScaleFromFieldMetadata(vector);
    if (vector.getField().getChildren().isEmpty()) {
      return new BigIntToTimestampLTZConverter(vector, idx, context, scale);
    } else if (vector.getField().getChildren().size() == 2) {
      return new TwoFieldStructToTimestampLTZConverter(vector, idx, context, scale);
    }
    throw new SFSQLException(
        "Unsupported Arrow physical layout for TIMESTAMP_LTZ: "
            + vector.getField().getChildren().size()
            + " struct children");
  }

  /**
   * Build the {@code TIMESTAMP_TZ} converter for {@code vector}, selecting by struct child count (a
   * two-field {@code {epoch, timezone}} struct at scale 0, or a three-field {@code {epoch,
   * fraction, timezone}} struct otherwise), mirroring snowflake-jdbc. {@code TIMESTAMP_TZ} is
   * always a struct — there is no compact {@code Int64} form — and a bare {@code TIMESTAMP} never
   * maps to it.
   */
  private static ArrowVectorConverter initTimestampTzConverter(
      Column vector, DataConversionContext context, int idx) {
    int scale = getScaleFromFieldMetadata(vector);
    if (vector.getField().getChildren().size() == 2) {
      return new TwoFieldStructToTimestampTZConverter(vector, idx, context, scale);
    } else if (vector.getField().getChildren().size() == 3) {
      return new ThreeFieldStructToTimestampTZConverter(vector, idx, context, scale);
    }
    throw new SFSQLException(
        "Unsupported Arrow physical layout for TIMESTAMP_TZ: "
            + vector.getField().getChildren().size()
            + " struct children");
  }
}
