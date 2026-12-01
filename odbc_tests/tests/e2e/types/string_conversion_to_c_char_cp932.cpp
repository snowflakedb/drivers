// String to SQL_C_CHAR conversion tests under the Windows ANSI code page 932 (Shift_JIS)

#include <Windows.h>
#include <sql.h>
#include <sqlext.h>

#include <cstring>
#include <string>

#include <catch2/catch_test_macros.hpp>

#include "Connection.hpp"
#include "SchemaFixtures.hpp"
#include "compatibility.hpp"
#include "odbc_matchers.hpp"

// U+3042 is the two bytes 0x82 0xA0 in code page 932. After 49 ASCII bytes, the lead byte of the
// first one lands on the last payload byte of a 51-byte buffer.
TEST_CASE_METHOD(ConnFixture,
                 "should fill the buffer when a double-byte character straddles the SQL_C_CHAR truncation point",
                 "[e2e][types][datatype][string][conversion][char]") {
  // Given Snowflake client is logged in
  // And The process ANSI code page is 932
  REQUIRE(GetACP() == 932);

  // When Query selecting 49 ASCII characters followed by three U+3042 is executed
  auto stmt = conn.execute_fetch("SELECT REPEAT('x', 49) || REPEAT(CHR(12354), 3)");

  // And Data is retrieved in parts with a 51-byte buffer
  char first[51];
  char rest[51];
  memset(first, 0xFF, sizeof(first));
  memset(rest, 0xFF, sizeof(rest));
  SQLLEN first_indicator = 0;
  SQLLEN rest_indicator = 0;
  SQLRETURN ret = SQLGetData(stmt.getHandle(), 1, SQL_C_CHAR, first, sizeof(first), &first_indicator);
  REQUIRE_EXPECTED_WARNING(ret, "01004", stmt.getHandle(), SQL_HANDLE_STMT);
  ret = SQLGetData(stmt.getHandle(), 1, SQL_C_CHAR, rest, sizeof(rest), &rest_indicator);
  REQUIRE_THAT(OdbcResult(ret, SQL_HANDLE_STMT, stmt.getHandle()), OdbcMatchers::Succeeded());

  // Then The parts concatenate to the code page 932 encoding of the value
  CHECK(std::string(first) + rest == std::string(49, 'x') + "\x82\xA0\x82\xA0\x82\xA0");

  // And The first part fills the buffer and splits the double-byte character
  NEW_DRIVER_ONLY("BD#sql-c-char-getdata-splits-double-byte-characters") {
    CHECK(strlen(first) == sizeof(first) - 1);
    CHECK(first_indicator == 55);
    CHECK(rest_indicator == 5);
  }
  OLD_DRIVER_ONLY("BD#sql-c-char-getdata-splits-double-byte-characters") {
    CHECK(strlen(first) == sizeof(first) - 2);
    CHECK(first_indicator == SQL_NO_TOTAL);
    CHECK(rest_indicator == 6);
  }
}
