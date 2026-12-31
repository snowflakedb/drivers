// String to SQL_C_NUMERIC conversion tests
// Tests converting Snowflake VARCHAR/STRING type to SQL_C_NUMERIC

#include <sql.h>
#include <sqlext.h>
#include <sqltypes.h>

#include <cstring>
#include <string>

#include <catch2/catch_test_macros.hpp>

#include "Connection.hpp"
#include "SchemaFixtures.hpp"
#include "compatibility.hpp"
#include "conversion_checks.hpp"
#include "get_data.hpp"
#include "get_descriptor.hpp"
#include "odbc_cast.hpp"

static long long numeric_val_to_int(const SQL_NUMERIC_STRUCT& num) {
  long long result = 0;
  long long multiplier = 1;
  for (int i = 0; i < SQL_MAX_NUMERIC_LEN; i++) {
    result += static_cast<long long>(num.val[i]) * multiplier;
    multiplier *= 256;
  }
  return result;
}

static unsigned int to_unsigned_int(char c) { return static_cast<unsigned int>((unsigned char)c); }

// Filled with 0xFF, so that a field the driver does not write fails its check.
static SQL_NUMERIC_STRUCT unwritten_numeric() {
  SQL_NUMERIC_STRUCT num;
  std::memset(&num, 0xFF, sizeof(num));
  return num;
}

TEST_CASE_METHOD(ConnSchemaFixture, "should convert string literals to SQL_C_NUMERIC",
                 "[e2e][types][datatype][string][conversion][numeric]") {
  // Given Snowflake client is logged in

  // When Query selecting various numeric string formats is executed
  auto stmt = conn.execute_fetch(
      "SELECT '12345' AS c1, '-67890' AS c2, '0' AS c3, "
      "'123.456' AS c4, '  999  ' AS c5, '+42' AS c6, "
      "'00123' AS c7, '1.5432e3' AS c8, '123456789012345678901234567890' AS c9, NULL::STRING AS c10");

  // Then positive integer '12345' should convert correctly
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 1);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 12345);
  }

  // And negative integer '-67890' should convert correctly
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 2);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 0);  // Negative
    CHECK(numeric_val_to_int(num) == 67890);
  }

  // And zero '0' should convert correctly
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 3);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Zero is positive
    CHECK(numeric_val_to_int(num) == 0);
  }

  // And decimal '123.456' should convert correctly with appropriate scale
  {
    auto num = check_fractional_truncation<SQL_C_NUMERIC>(stmt, 4);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 123);
  }

  // And whitespace '  999  ' should be stripped
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 5);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 999);
  }

  // And explicit plus sign '+42' should be handled
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 6);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 42);
  }

  // And leading zeros '00123' should be handled
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 7);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 123);
  }

  // And scientific notation '1.5432e3' should convert correctly (1.5432e3 = 1543)
  {
    auto num = check_fractional_truncation<SQL_C_NUMERIC>(stmt, 8);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(numeric_val_to_int(num) == 1543);
  }

  // And very large integer '123456789012345678901234567890' should convert correctly to 18EE90FF6C373E0EE4E3F0AD2
  {
    auto num = get_data<SQL_C_NUMERIC>(stmt, 9);
    CHECK(num.precision == 38);
    CHECK(num.scale == 0);
    CHECK(num.sign == 1);  // Positive
    CHECK(to_unsigned_int(num.val[0]) == 0xD2);
    CHECK(to_unsigned_int(num.val[1]) == 0x0A);
    CHECK(to_unsigned_int(num.val[2]) == 0x3F);
    CHECK(to_unsigned_int(num.val[3]) == 0x4E);
    CHECK(to_unsigned_int(num.val[4]) == 0xEE);
    CHECK(to_unsigned_int(num.val[5]) == 0xE0);
    CHECK(to_unsigned_int(num.val[6]) == 0x73);
    CHECK(to_unsigned_int(num.val[7]) == 0xC3);
    CHECK(to_unsigned_int(num.val[8]) == 0xF6);
    CHECK(to_unsigned_int(num.val[9]) == 0x0F);
    CHECK(to_unsigned_int(num.val[10]) == 0xE9);
    CHECK(to_unsigned_int(num.val[11]) == 0x8E);
    CHECK(to_unsigned_int(num.val[12]) == 0x01);
    CHECK(to_unsigned_int(num.val[13]) == 0x00);
    CHECK(to_unsigned_int(num.val[14]) == 0x00);
    CHECK(to_unsigned_int(num.val[15]) == 0x00);
  }

  // And NULL should return SQL_NULL_DATA indicator
  {
    SQL_NUMERIC_STRUCT num;
    SQLLEN indicator;
    SQLRETURN ret = get_data_raw(stmt, 10, SQL_C_NUMERIC, &num, &indicator);
    REQUIRE_ODBC(ret, stmt);
    CHECK(indicator == SQL_NULL_DATA);
  }
}

TEST_CASE_METHOD(ConnSchemaFixture, "should apply SQL_DESC_SCALE when converting string to SQL_C_NUMERIC",
                 "[e2e][types][datatype][string][conversion][numeric]") {
  // Given SQL_DESC_PRECISION and SQL_DESC_SCALE are set for a bound SQL_C_NUMERIC column
  auto stmt = conn.createStatement();
  SQL_NUMERIC_STRUCT num = unwritten_numeric();
  SQLLEN indicator = SQL_NULL_DATA;
  SQLRETURN ret = SQLBindCol(stmt.getHandle(), 1, SQL_C_NUMERIC, &num, sizeof(num), &indicator);
  REQUIRE_ODBC(ret, stmt);
  const SQLHDESC ard = get_descriptor(stmt.getHandle(), SQL_ATTR_APP_ROW_DESC);
  ret = SQLSetDescField(ard, 1, SQL_DESC_PRECISION, reinterpret_cast<SQLPOINTER>(10), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ret = SQLSetDescField(ard, 1, SQL_DESC_SCALE, reinterpret_cast<SQLPOINTER>(2), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ret = SQLSetDescField(ard, 1, SQL_DESC_DATA_PTR, &num, 0);
  REQUIRE(ret == SQL_SUCCESS);

  // When Query selecting strings with two, zero and three decimal places is executed
  ret = SQLExecDirect(stmt.getHandle(),
                      sqlchar("SELECT column2 FROM VALUES (1, '12.34'), (2, '-5'), (3, '1.239') ORDER BY column1"),
                      SQL_NTS);
  REQUIRE_ODBC(ret, stmt);

  // Then '12.34' should be returned as 1234 with scale 2
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC(ret, stmt);
  CHECK(indicator == sizeof(SQL_NUMERIC_STRUCT));
  CHECK(num.precision == 10);
  CHECK(num.scale == 2);
  CHECK(num.sign == 1);
  CHECK(numeric_val_to_int(num) == 1234);

  // And '-5' should be returned as -500 with scale 2
  num = unwritten_numeric();
  indicator = SQL_NULL_DATA;
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC(ret, stmt);
  CHECK(indicator == sizeof(SQL_NUMERIC_STRUCT));
  CHECK(num.precision == 10);
  CHECK(num.scale == 2);
  CHECK(num.sign == 0);
  CHECK(numeric_val_to_int(num) == 500);

  // And '1.239' should lose its last digit with a warning
  num = unwritten_numeric();
  indicator = SQL_NULL_DATA;
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_EXPECTED_WARNING(ret, "01S07", stmt.getHandle(), SQL_HANDLE_STMT);
  CHECK(indicator == sizeof(SQL_NUMERIC_STRUCT));
  CHECK(num.precision == 10);
  CHECK(num.scale == 2);
  CHECK(num.sign == 1);
  CHECK(numeric_val_to_int(num) == 123);
}

TEST_CASE_METHOD(ConnSchemaFixture, "should apply SQL_DESC_SCALE to string in SQLGetData only with SQL_ARD_TYPE",
                 "[e2e][types][datatype][string][conversion][numeric]") {
  // Given SQL_DESC_PRECISION and SQL_DESC_SCALE are set for two string columns that are not bound
  auto stmt = conn.execute_fetch("SELECT '12.34', '12.34'");
  const SQLHDESC ard = get_descriptor(stmt.getHandle(), SQL_ATTR_APP_ROW_DESC);
  SQLRETURN ret = SQL_SUCCESS;
  for (const SQLSMALLINT column : {1, 2}) {
    ret = SQLSetDescField(ard, column, SQL_DESC_TYPE, reinterpret_cast<SQLPOINTER>(SQL_C_NUMERIC), 0);
    REQUIRE(ret == SQL_SUCCESS);
    ret = SQLSetDescField(ard, column, SQL_DESC_PRECISION, reinterpret_cast<SQLPOINTER>(10), 0);
    REQUIRE(ret == SQL_SUCCESS);
    ret = SQLSetDescField(ard, column, SQL_DESC_SCALE, reinterpret_cast<SQLPOINTER>(2), 0);
    REQUIRE(ret == SQL_SUCCESS);
  }

  // When The first string is read as SQL_C_NUMERIC and the second one as SQL_ARD_TYPE
  SQL_NUMERIC_STRUCT as_numeric = unwritten_numeric();
  SQLLEN numeric_indicator = SQL_NULL_DATA;
  ret = SQLGetData(stmt.getHandle(), 1, SQL_C_NUMERIC, &as_numeric, sizeof(as_numeric), &numeric_indicator);
  REQUIRE_EXPECTED_WARNING(ret, "01S07", stmt.getHandle(), SQL_HANDLE_STMT);
  SQL_NUMERIC_STRUCT as_ard_type = unwritten_numeric();
  SQLLEN ard_type_indicator = SQL_NULL_DATA;
  ret = SQLGetData(stmt.getHandle(), 2, SQL_ARD_TYPE, &as_ard_type, sizeof(as_ard_type), &ard_type_indicator);

  // Then SQL_C_NUMERIC should use the default precision and scale
  CHECK(numeric_indicator == sizeof(SQL_NUMERIC_STRUCT));
  CHECK(as_numeric.precision == 38);
  CHECK(as_numeric.scale == 0);
  CHECK(as_numeric.sign == 1);
  CHECK(numeric_val_to_int(as_numeric) == 12);

  NON_IODBC {
    // And SQL_ARD_TYPE should use the ones from the descriptor
    REQUIRE_ODBC_SUCCESS(ret, stmt);
    CHECK(ard_type_indicator == sizeof(SQL_NUMERIC_STRUCT));
    CHECK(as_ard_type.precision == 10);
    CHECK(as_ard_type.scale == 2);
    CHECK(as_ard_type.sign == 1);
    CHECK(numeric_val_to_int(as_ard_type) == 1234);
  }
  IODBC_ONLY {
    // And the iODBC driver manager rejects SQL_ARD_TYPE in SQLGetData with the ODBC 2.x
    //   SQLSTATE S1003 (program type out of range) before the call reaches the driver
    REQUIRE_EXPECTED_ERROR(ret, "S1003", stmt.getHandle(), SQL_HANDLE_STMT);
  }
}
