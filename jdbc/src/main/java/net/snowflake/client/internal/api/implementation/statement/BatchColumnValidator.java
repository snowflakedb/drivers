package net.snowflake.client.internal.api.implementation.statement;

import java.util.List;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.api.implementation.statement.PreparedStatementBindingSerializer.ParameterValue;
import net.snowflake.client.internal.util.SnowflakeTypeHelper.JavaDataType;

final class BatchColumnValidator {

  private BatchColumnValidator() {}

  static void validate(int parameterIndex, ParameterValue existing, ParameterValue newValue) {
    if (newValue == null) {
      throw new SFSQLException("Missing value for parameter index: " + parameterIndex);
    }
    if (existing == null) {
      return;
    }
    String stringValue = (String) newValue.value();
    if (stringValue == null) {
      return;
    }
    SnowflakeType prevType = existing.bindType();
    SnowflakeType newType = newValue.bindType();
    if (prevType == SnowflakeType.ANY || prevType == newType) {
      return;
    }
    @SuppressWarnings("unchecked")
    List<String> values = (List<String>) existing.value();
    if (allNullsSoFar(values)) {
      return;
    }
    int prevRow = values.size();
    throw SFSQLException.fromErrorCode(
        ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED,
        javaType(prevType).name(),
        javaType(newType).name(),
        String.valueOf(parameterIndex),
        String.valueOf(prevRow + 1));
  }

  private static JavaDataType javaType(SnowflakeType type) {
    switch (type) {
      case INTEGER:
        return JavaDataType.JAVA_LONG;
      case FIXED:
      case DECFLOAT:
        return JavaDataType.JAVA_BIGDECIMAL;
      case REAL:
        return JavaDataType.JAVA_DOUBLE;
      case TIMESTAMP:
      case TIME:
      case TIMESTAMP_LTZ:
      case TIMESTAMP_NTZ:
      case TIMESTAMP_TZ:
      case DATE:
        return JavaDataType.JAVA_TIMESTAMP;
      case INTERVAL_YEAR_MONTH:
        return JavaDataType.JAVA_PERIOD;
      case INTERVAL_DAY_TIME:
        return JavaDataType.JAVA_DURATION;
      case BOOLEAN:
        return JavaDataType.JAVA_BOOLEAN;
      case BINARY:
        return JavaDataType.JAVA_BYTES;
      case ANY:
        return JavaDataType.JAVA_OBJECT;
      default:
        return JavaDataType.JAVA_STRING;
    }
  }

  private static boolean allNullsSoFar(List<String> values) {
    for (String v : values) {
      if (v != null) {
        return false;
      }
    }
    return true;
  }
}
