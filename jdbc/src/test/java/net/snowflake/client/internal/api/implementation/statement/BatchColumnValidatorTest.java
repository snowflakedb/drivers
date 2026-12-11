package net.snowflake.client.internal.api.implementation.statement;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.util.Arrays;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.api.implementation.statement.PreparedStatementBindingSerializer.ParameterValue;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;

class BatchColumnValidatorTest {

  @Test
  void shouldNameParameterTypesAndRowsWhenNonNullColumnChangesType() {
    ParameterValue existingIntColumn =
        new ParameterValue(SnowflakeType.INTEGER, Arrays.asList(null, "42"));
    ParameterValue newTextScalar = new ParameterValue(SnowflakeType.TEXT, "hello");

    SFSQLException thrown =
        assertThrows(
            SFSQLException.class,
            () -> BatchColumnValidator.validate(2, existingIntColumn, newTextScalar));

    assertEquals(ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED, thrown.getErrorCode());
    assertEquals(
        ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED.getSqlState(),
        thrown.toSQLException().getSQLState());
    assertEquals(
        "Array bind for values with mixed types not supported. Previous type: JAVA_LONG, Current"
            + " type: JAVA_STRING at Column: 2, Row: 3.",
        thrown.getMessage());
  }

  @Test
  void shouldNameBigDecimalWhenFixedColumnChangesToText() {
    ParameterValue existingFixedColumn =
        new ParameterValue(SnowflakeType.FIXED, Arrays.asList("1"));
    ParameterValue newTextScalar = new ParameterValue(SnowflakeType.TEXT, "hello");

    SFSQLException thrown =
        assertThrows(
            SFSQLException.class,
            () -> BatchColumnValidator.validate(1, existingFixedColumn, newTextScalar));

    assertEquals(
        "Array bind for values with mixed types not supported. Previous type: JAVA_BIGDECIMAL,"
            + " Current type: JAVA_STRING at Column: 1, Row: 2.",
        thrown.getMessage());
  }

  @ParameterizedTest(name = "shouldNameJavaTypeOfPreviousColumn {0} as {1}")
  @CsvSource({
    "ARRAY, JAVA_STRING",
    "BINARY, JAVA_BYTES",
    "BOOLEAN, JAVA_BOOLEAN",
    "CHAR, JAVA_STRING",
    "DATE, JAVA_TIMESTAMP",
    "DECFLOAT, JAVA_BIGDECIMAL",
    "FIXED, JAVA_BIGDECIMAL",
    "INTEGER, JAVA_LONG",
    "OBJECT, JAVA_STRING",
    "MAP, JAVA_STRING",
    "REAL, JAVA_DOUBLE",
    "TEXT, JAVA_STRING",
    "TIME, JAVA_TIMESTAMP",
    "TIMESTAMP, JAVA_TIMESTAMP",
    "TIMESTAMP_LTZ, JAVA_TIMESTAMP",
    "TIMESTAMP_NTZ, JAVA_TIMESTAMP",
    "TIMESTAMP_TZ, JAVA_TIMESTAMP",
    "INTERVAL_YEAR_MONTH, JAVA_PERIOD",
    "INTERVAL_DAY_TIME, JAVA_DURATION",
    "VARIANT, JAVA_STRING",
    "GEOGRAPHY, JAVA_STRING",
    "GEOMETRY, JAVA_STRING",
    "VECTOR, JAVA_STRING"
  })
  void shouldNameJavaTypeOfPreviousColumnLikeLegacyDriver(
      SnowflakeType previousType, String javaType) {
    ParameterValue existing = new ParameterValue(previousType, Arrays.asList("1"));
    ParameterValue anyScalar = new ParameterValue(SnowflakeType.ANY, "x");

    SFSQLException thrown =
        assertThrows(
            SFSQLException.class, () -> BatchColumnValidator.validate(1, existing, anyScalar));

    assertEquals(
        "Array bind for values with mixed types not supported. Previous type: "
            + javaType
            + ", Current type: JAVA_OBJECT at Column: 1, Row: 2.",
        thrown.getMessage());
  }

  @ParameterizedTest(name = "shouldNameJavaTypeOfNewValue {0} as {1}")
  @CsvSource({
    "ANY, JAVA_OBJECT",
    "ARRAY, JAVA_STRING",
    "BINARY, JAVA_BYTES",
    "BOOLEAN, JAVA_BOOLEAN",
    "CHAR, JAVA_STRING",
    "DATE, JAVA_TIMESTAMP",
    "DECFLOAT, JAVA_BIGDECIMAL",
    "INTEGER, JAVA_LONG",
    "OBJECT, JAVA_STRING",
    "MAP, JAVA_STRING",
    "REAL, JAVA_DOUBLE",
    "TEXT, JAVA_STRING",
    "TIME, JAVA_TIMESTAMP",
    "TIMESTAMP, JAVA_TIMESTAMP",
    "TIMESTAMP_LTZ, JAVA_TIMESTAMP",
    "TIMESTAMP_NTZ, JAVA_TIMESTAMP",
    "TIMESTAMP_TZ, JAVA_TIMESTAMP",
    "INTERVAL_YEAR_MONTH, JAVA_PERIOD",
    "INTERVAL_DAY_TIME, JAVA_DURATION",
    "VARIANT, JAVA_STRING",
    "GEOGRAPHY, JAVA_STRING",
    "GEOMETRY, JAVA_STRING",
    "VECTOR, JAVA_STRING"
  })
  void shouldNameJavaTypeOfNewValueLikeLegacyDriver(SnowflakeType newType, String javaType) {
    ParameterValue existing = new ParameterValue(SnowflakeType.FIXED, Arrays.asList("1"));
    ParameterValue scalar = new ParameterValue(newType, "x");

    SFSQLException thrown =
        assertThrows(
            SFSQLException.class, () -> BatchColumnValidator.validate(1, existing, scalar));

    assertEquals(
        "Array bind for values with mixed types not supported. Previous type: JAVA_BIGDECIMAL,"
            + " Current type: "
            + javaType
            + " at Column: 1, Row: 2.",
        thrown.getMessage());
  }
}
