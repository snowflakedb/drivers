#include <sql.h>
#include <sqlext.h>
#include <sqltypes.h>

#include <cstdint>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

#include <catch2/catch_test_macros.hpp>

#include "Connection.hpp"
#include "HandleWrapper.hpp"
#include "ProcedureSchema.hpp"
#include "ReadOnlyDbFixture.hpp"
#include "Schema.hpp"
#include "SchemaFixtures.hpp"
#include "WideString.hpp"
#include "compatibility.hpp"
#include "conversion_checks.hpp"
#include "geo_test_helpers.hpp"
#include "get_data.hpp"
#include "odbc_cast.hpp"
#include "odbc_matchers.hpp"
#include "query_helpers.hpp"
#include "sf_odbc.h"
#include "test_setup.hpp"

namespace {

struct SqlTypeInfo {
  SQLSMALLINT described = -999;
  SQLLEN concise = -999;
  SQLLEN verbose = -999;
  std::string type_name;
};

struct ExpectedSqlType {
  SQLSMALLINT concise;
  SQLSMALLINT verbose;
  std::string type_name;
};

struct CatalogTypeInfo {
  SQLSMALLINT data_type = -999;
  std::string type_name;
  SQLSMALLINT sql_data_type = -999;
  SQLSMALLINT datetime_sub = -999;
  SQLLEN datetime_sub_indicator = -999;
};

struct CatalogTypeColumns {
  SQLUSMALLINT data_type;
  SQLUSMALLINT type_name;
  SQLUSMALLINT sql_data_type;
  SQLUSMALLINT datetime_sub;
};

constexpr CatalogTypeColumns kSqlColumnsTypeColumns = {5, 6, 14, 15};
constexpr CatalogTypeColumns kSqlProcedureColumnsTypeColumns = {6, 7, 15, 16};

enum class MetadataPath { Execute, ExecuteEmpty, Prepare, PrepareThenExecute };

constexpr MetadataPath kMetadataPaths[] = {MetadataPath::Execute, MetadataPath::ExecuteEmpty, MetadataPath::Prepare,
                                           MetadataPath::PrepareThenExecute};

constexpr const char* kFlagStates[] = {"FALSE", "TRUE"};

const char* path_name(MetadataPath path) {
  switch (path) {
    case MetadataPath::Execute:
      return "SQLExecDirect with rows";
    case MetadataPath::ExecuteEmpty:
      return "SQLExecDirect with no rows";
    case MetadataPath::Prepare:
      return "SQLPrepare before SQLExecute";
    case MetadataPath::PrepareThenExecute:
      return "SQLPrepare then SQLExecute";
  }
  return "unknown";
}

bool flag_on(const char* flag_state) { return std::string(flag_state) == "TRUE"; }

void set_flag(Connection& conn, const char* flag_state) {
  conn.execute(std::string("ALTER SESSION SET ODBC_USE_CUSTOM_SQL_DATA_TYPES = ") + flag_state);
}

std::string flag_off_timestamp_type_name(const char* variant) {
  OLD_DRIVER_ONLY("BD#169") { return "TYPE_TIMESTAMP"; }
  return variant;
}

SqlTypeInfo read_sql_type_info(const StatementHandleWrapper& stmt, SQLUSMALLINT col) {
  INFO("column " << col);
  SqlTypeInfo info;
  SQLRETURN ret =
      SQLDescribeCol(stmt.getHandle(), col, nullptr, 0, nullptr, &info.described, nullptr, nullptr, nullptr);
  REQUIRE_ODBC(ret, stmt);
  ret = SQLColAttribute(stmt.getHandle(), col, SQL_DESC_CONCISE_TYPE, nullptr, 0, nullptr, &info.concise);
  REQUIRE_ODBC(ret, stmt);
  ret = SQLColAttribute(stmt.getHandle(), col, SQL_DESC_TYPE, nullptr, 0, nullptr, &info.verbose);
  REQUIRE_ODBC(ret, stmt);

  char name[64];
  std::memset(name, 0xFF, sizeof(name));
  SQLSMALLINT name_length = -1;
  ret = SQLColAttribute(stmt.getHandle(), col, SQL_DESC_TYPE_NAME, name, sizeof(name), &name_length, nullptr);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(name_length >= 0);
  REQUIRE(static_cast<size_t>(name_length) < sizeof(name));
  info.type_name.assign(name, static_cast<size_t>(name_length));
  return info;
}

std::vector<SqlTypeInfo> describe_columns(Connection& conn, MetadataPath path, const std::string& select_list,
                                          const std::string& source, SQLSMALLINT column_count) {
  std::string query = "SELECT " + select_list + " FROM " + source;
  if (path == MetadataPath::ExecuteEmpty) {
    query += " WHERE FALSE";
  }
  INFO(query);
  const auto stmt = conn.createStatement();
  SQLRETURN ret;
  if (path == MetadataPath::Execute || path == MetadataPath::ExecuteEmpty) {
    ret = SQLExecDirect(stmt.getHandle(), sqlchar(query.c_str()), SQL_NTS);
    REQUIRE_ODBC(ret, stmt);
  } else {
    ret = SQLPrepare(stmt.getHandle(), sqlchar(query.c_str()), SQL_NTS);
    REQUIRE_ODBC(ret, stmt);
    if (path == MetadataPath::PrepareThenExecute) {
      for (SQLSMALLINT col = 1; col <= column_count; ++col) {
        (void)read_sql_type_info(stmt, static_cast<SQLUSMALLINT>(col));
      }
      ret = SQLExecute(stmt.getHandle());
      REQUIRE_ODBC(ret, stmt);
    }
  }

  SQLSMALLINT actual_count = -1;
  ret = SQLNumResultCols(stmt.getHandle(), &actual_count);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(actual_count == column_count);

  std::vector<SqlTypeInfo> infos;
  for (SQLSMALLINT col = 1; col <= column_count; ++col) {
    infos.push_back(read_sql_type_info(stmt, static_cast<SQLUSMALLINT>(col)));
  }
  return infos;
}

void check_sql_type(const SqlTypeInfo& actual, const ExpectedSqlType& expected) {
  CHECK(actual.described == expected.concise);
  CHECK(actual.concise == static_cast<SQLLEN>(expected.concise));
  CHECK(actual.verbose == static_cast<SQLLEN>(expected.verbose));
  CHECK(actual.type_name == expected.type_name);
}

bool is_vendor_code(SQLLEN sql_type) { return sql_type >= SQL_SF_TIMESTAMP_LTZ && sql_type <= SQL_SF_VARIANT; }

void check_same_sql_type(const SqlTypeInfo& flag_true, const SqlTypeInfo& flag_false) {
  CHECK(flag_true.described == flag_false.described);
  CHECK(flag_true.concise == flag_false.concise);
  CHECK(flag_true.verbose == flag_false.verbose);
  CHECK(flag_true.type_name == flag_false.type_name);
  CHECK_FALSE(is_vendor_code(flag_true.concise));
  CHECK_FALSE(is_vendor_code(flag_true.verbose));
}

CatalogTypeInfo read_catalog_type_columns(const StatementHandleWrapper& stmt, const CatalogTypeColumns& columns) {
  CatalogTypeInfo info;
  SQLLEN indicator = -999;
  SQLRETURN ret = SQLGetData(stmt.getHandle(), columns.data_type, SQL_C_SSHORT, &info.data_type, 0, &indicator);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(indicator == sizeof(SQLSMALLINT));

  char name[64];
  std::memset(name, 0xFF, sizeof(name));
  indicator = -999;
  ret = SQLGetData(stmt.getHandle(), columns.type_name, SQL_C_CHAR, name, sizeof(name), &indicator);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(indicator > 0);
  REQUIRE(static_cast<size_t>(indicator) < sizeof(name));
  REQUIRE(name[indicator] == '\0');
  info.type_name.assign(name, static_cast<size_t>(indicator));

  indicator = -999;
  ret = SQLGetData(stmt.getHandle(), columns.sql_data_type, SQL_C_SSHORT, &info.sql_data_type, 0, &indicator);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(indicator == sizeof(SQLSMALLINT));

  ret = SQLGetData(stmt.getHandle(), columns.datetime_sub, SQL_C_SSHORT, &info.datetime_sub, 0,
                   &info.datetime_sub_indicator);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE((info.datetime_sub_indicator == sizeof(SQLSMALLINT) || info.datetime_sub_indicator == SQL_NULL_DATA));
  return info;
}

CatalogTypeInfo read_catalog_type(Connection& conn, const std::string& table, const std::string& column) {
  INFO("SQLColumns " << table << "." << column);
  const auto stmt = conn.createStatement();
  SQLRETURN ret = SQLSetStmtAttr(stmt.getHandle(), SQL_ATTR_METADATA_ID, sqlptr_value(SQL_TRUE), 0);
  REQUIRE_ODBC(ret, stmt);
  const std::string catalog = get_current_database(conn.handleWrapper().getHandle());
  ret = SQLColumns(stmt.getHandle(), sqlchar(catalog.c_str()), SQL_NTS, sqlchar(Schema::name().c_str()), SQL_NTS,
                   sqlchar(table.c_str()), SQL_NTS, sqlchar(column.c_str()), SQL_NTS);
  REQUIRE_ODBC(ret, stmt);
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC(ret, stmt);

  const CatalogTypeInfo info = read_catalog_type_columns(stmt, kSqlColumnsTypeColumns);

  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC_NO_DATA(ret, stmt);
  return info;
}

CatalogTypeInfo read_procedure_column_type(Connection& conn, const std::string& schema, const std::string& procedure,
                                           const std::string& argument) {
  INFO("SQLProcedureColumns " << schema << "." << procedure << "." << argument);
  const auto stmt = conn.createStatement();
  SQLRETURN ret = SQLSetStmtAttr(stmt.getHandle(), SQL_ATTR_METADATA_ID, sqlptr_value(SQL_TRUE), 0);
  REQUIRE_ODBC(ret, stmt);
  const std::string catalog = get_current_database(conn.handleWrapper().getHandle());
  ret = SQLProcedureColumns(stmt.getHandle(), sqlchar(catalog.c_str()), SQL_NTS, sqlchar(schema.c_str()), SQL_NTS,
                            sqlchar(procedure.c_str()), SQL_NTS, sqlchar(argument.c_str()), SQL_NTS);
  REQUIRE_ODBC(ret, stmt);
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC(ret, stmt);

  const CatalogTypeInfo info = read_catalog_type_columns(stmt, kSqlProcedureColumnsTypeColumns);

  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC_NO_DATA(ret, stmt);
  return info;
}

CatalogTypeInfo read_procedure_return_type(Connection& conn, const std::string& schema, const std::string& procedure) {
  INFO("SQLProcedureColumns return value " << schema << "." << procedure);
  const auto stmt = conn.createStatement();
  const std::string catalog = get_current_database(conn.handleWrapper().getHandle());
  SQLRETURN ret = SQLProcedureColumns(stmt.getHandle(), sqlchar(catalog.c_str()), SQL_NTS, sqlchar(schema.c_str()),
                                      SQL_NTS, sqlchar(procedure.c_str()), SQL_NTS, nullptr, 0);
  REQUIRE_ODBC(ret, stmt);
  ret = SQLFetch(stmt.getHandle());
  REQUIRE_ODBC(ret, stmt);

  SQLSMALLINT column_type = -999;
  SQLLEN indicator = -999;
  ret = SQLGetData(stmt.getHandle(), 5, SQL_C_SSHORT, &column_type, 0, &indicator);
  REQUIRE_ODBC(ret, stmt);
  REQUIRE(indicator == sizeof(SQLSMALLINT));
  REQUIRE(column_type == SQL_RETURN_VALUE);

  return read_catalog_type_columns(stmt, kSqlProcedureColumnsTypeColumns);
}

void check_timestamp_catalog_type(const CatalogTypeInfo& info, const char* flag_state, SQLSMALLINT vendor_code,
                                  const char* type_name) {
  if (flag_on(flag_state)) {
    CHECK(info.data_type == vendor_code);
    CHECK(info.sql_data_type == vendor_code);
    CHECK(info.type_name == type_name);
  } else {
    CHECK(info.data_type == SQL_TYPE_TIMESTAMP);
    CHECK(info.type_name == "TIMESTAMP");
    NEW_DRIVER_ONLY("BD#125") { CHECK(info.sql_data_type == SQL_DATETIME); }
    OLD_DRIVER_ONLY("BD#125") { CHECK(info.sql_data_type == SQL_TYPE_TIMESTAMP); }
  }
  CHECK(info.datetime_sub_indicator == sizeof(SQLSMALLINT));
  CHECK(info.datetime_sub == SQL_CODE_TIMESTAMP);
}

void create_timestamp_table(Connection& conn) {
  conn.execute("CREATE TEMPORARY TABLE CST_TS (NTZ TIMESTAMP_NTZ(9), LTZ TIMESTAMP_LTZ(9), TZ TIMESTAMP_TZ(9))");
  conn.execute(
      "INSERT INTO CST_TS SELECT '2024-01-02 03:04:05.123456789'::TIMESTAMP_NTZ(9), "
      "'2024-01-02 03:04:05.123456789'::TIMESTAMP_LTZ(9), '2024-01-02 03:04:05.123456789 +01:00'::TIMESTAMP_TZ(9)");
}

void create_semi_structured_table(Connection& conn) {
  conn.execute("CREATE TEMPORARY TABLE CST_SEMI (ARR ARRAY, OBJ OBJECT, VAR VARIANT)");
  conn.execute(
      "INSERT INTO CST_SEMI SELECT ARRAY_CONSTRUCT(1, 2), OBJECT_CONSTRUCT('a', 1), PARSE_JSON('{\"k\":\"v\"}')");
}

void create_geo_table(Connection& conn) {
  conn.execute("CREATE TEMPORARY TABLE CST_GEO (GEOG GEOGRAPHY, GEOM GEOMETRY)");
  conn.execute("INSERT INTO CST_GEO SELECT TO_GEOGRAPHY('POINT(-122.35 37.55)'), TO_GEOMETRY('POINT(1820.12 890.56)')");
}

void set_geo_output_format(Connection& conn, const char* format) {
  conn.execute(std::string("ALTER SESSION SET GEOGRAPHY_OUTPUT_FORMAT = '") + format + "'");
  conn.execute(std::string("ALTER SESSION SET GEOMETRY_OUTPUT_FORMAT = '") + format + "'");
}

struct GeoFormatCase {
  const char* format;
  SQLSMALLINT flag_false;
  SQLSMALLINT flag_true;
};

constexpr GeoFormatCase kGeoFormatCases[] = {
    {"WKT", SQL_VARCHAR, SQL_VARCHAR}, {"EWKT", SQL_VARCHAR, SQL_VARCHAR}, {"GeoJSON", SQL_VARCHAR, SQL_SF_OBJECT},
    {"WKB", SQL_BINARY, SQL_BINARY},   {"EWKB", SQL_BINARY, SQL_BINARY},
};

}  // namespace

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report GEOGRAPHY and GEOMETRY result types for every output format and metadata path when "
                 "ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][geography][geometry]") {
  // Given A table with a GEOGRAPHY and a GEOMETRY column holding one row
  create_geo_table(conn);

  for (const auto& test_case : kGeoFormatCases) {
    for (const char* flag_state : kFlagStates) {
      // And GEOGRAPHY_OUTPUT_FORMAT and GEOMETRY_OUTPUT_FORMAT are <format>
      set_geo_output_format(conn, test_case.format);

      // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
      set_flag(conn, flag_state);

      for (const MetadataPath path : kMetadataPaths) {
        INFO(test_case.format << " ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state << " via " << path_name(path));

        // When The columns are described through <path>
        const auto infos = describe_columns(conn, path, "GEOG, GEOM", "CST_GEO", 2);

        // Then SQLDescribeCol DataType, SQL_DESC_CONCISE_TYPE, and SQL_DESC_TYPE are SQL_SF_OBJECT for GeoJSON with
        // the flag on, SQL_VARCHAR for text formats, and SQL_BINARY for binary formats
        // And SQL_DESC_TYPE_NAME is GEOGRAPHY and GEOMETRY
        const SQLSMALLINT sql_type = flag_on(flag_state) ? test_case.flag_true : test_case.flag_false;
        check_sql_type(infos[0], {sql_type, sql_type, "GEOGRAPHY"});
        check_sql_type(infos[1], {sql_type, sql_type, "GEOMETRY"});
      }
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report GEOGRAPHY and GEOMETRY catalog types in SQLColumns when ODBC_USE_CUSTOM_SQL_DATA_TYPES "
                 "is TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][geography][geometry][catalog]") {
  // Given A table with a GEOGRAPHY and a GEOMETRY column
  create_geo_table(conn);

  for (const char* format : {"WKT", "GeoJSON", "WKB"}) {
    for (const char* flag_state : kFlagStates) {
      INFO(format << " ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state);

      // And GEOGRAPHY_OUTPUT_FORMAT and GEOMETRY_OUTPUT_FORMAT are <format>
      set_geo_output_format(conn, format);

      // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
      set_flag(conn, flag_state);

      // When SQLColumns is called for each column
      const CatalogTypeInfo geog = read_catalog_type(conn, "CST_GEO", "GEOG");
      const CatalogTypeInfo geom = read_catalog_type(conn, "CST_GEO", "GEOM");

      // Then DATA_TYPE and SQL_DATA_TYPE are SQL_SF_OBJECT with the flag on and SQL_VARCHAR with it off
      const SQLSMALLINT expected = flag_on(flag_state) ? SQL_SF_OBJECT : SQL_VARCHAR;
      CHECK(geog.data_type == expected);
      CHECK(geog.sql_data_type == expected);
      CHECK(geom.data_type == expected);
      CHECK(geom.sql_data_type == expected);

      // And TYPE_NAME is GEOGRAPHY and GEOMETRY
      CHECK(geog.type_name == "GEOGRAPHY");
      CHECK(geom.type_name == "GEOMETRY");
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report timestamp result types for every metadata path when ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
                 "TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][timestamp]") {
  // Given A table with TIMESTAMP_NTZ, TIMESTAMP_LTZ, and TIMESTAMP_TZ columns holding one row
  create_timestamp_table(conn);

  for (const char* flag_state : kFlagStates) {
    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    for (const MetadataPath path : kMetadataPaths) {
      INFO("ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state << " via " << path_name(path));

      // When The columns are described through <path>
      const auto infos = describe_columns(conn, path, "NTZ, LTZ, TZ", "CST_TS", 3);

      // Then The flag selects vendor codes 2002, 2000, and 2001 and leaves SQL_TYPE_TIMESTAMP otherwise
      if (flag_on(flag_state)) {
        check_sql_type(infos[0], {SQL_SF_TIMESTAMP_NTZ, SQL_SF_TIMESTAMP_NTZ, "TIMESTAMP_NTZ"});
        check_sql_type(infos[1], {SQL_SF_TIMESTAMP_LTZ, SQL_SF_TIMESTAMP_LTZ, "TIMESTAMP_LTZ"});
        check_sql_type(infos[2], {SQL_SF_TIMESTAMP_TZ, SQL_SF_TIMESTAMP_TZ, "TIMESTAMP_TZ"});
      } else {
        check_sql_type(infos[0], {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_NTZ")});
        check_sql_type(infos[1], {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_LTZ")});
        check_sql_type(infos[2], {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_TZ")});
      }
    }
  }
}

TEST_CASE_METHOD(
    ConnSchemaFixture,
    "should report timestamp catalog types in SQLColumns when ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
    "[e2e][types][custom_sql_data_types][timestamp][catalog]") {
  // Given A table with TIMESTAMP_NTZ, TIMESTAMP_LTZ, TIMESTAMP_TZ, and TIMESTAMP columns
  conn.execute("ALTER SESSION SET TIMESTAMP_TYPE_MAPPING = TIMESTAMP_NTZ");
  conn.execute(
      "CREATE TEMPORARY TABLE CST_TS_CATALOG "
      "(NTZ TIMESTAMP_NTZ(9), LTZ TIMESTAMP_LTZ(9), TZ TIMESTAMP_TZ(9), TS TIMESTAMP)");

  struct Case {
    const char* column;
    SQLSMALLINT vendor_code;
    const char* type_name;
  };
  const Case cases[] = {{"NTZ", SQL_SF_TIMESTAMP_NTZ, "TIMESTAMP_NTZ"},
                        {"LTZ", SQL_SF_TIMESTAMP_LTZ, "TIMESTAMP_LTZ"},
                        {"TZ", SQL_SF_TIMESTAMP_TZ, "TIMESTAMP_TZ"},
                        {"TS", SQL_SF_TIMESTAMP_NTZ, "TIMESTAMP_NTZ"}};

  for (const char* flag_state : kFlagStates) {
    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    for (const Case& test_case : cases) {
      INFO(test_case.column << " ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state);

      // When SQLColumns is called for the column
      const CatalogTypeInfo info = read_catalog_type(conn, "CST_TS_CATALOG", test_case.column);

      // Then DATA_TYPE, SQL_DATA_TYPE, TYPE_NAME, and SQL_DATETIME_SUB match the flag state
      check_timestamp_catalog_type(info, flag_state, test_case.vendor_code, test_case.type_name);
    }
  }
}

TEST_CASE(
    "should report timestamp argument and return types in SQLProcedureColumns when ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
    "TRUE or FALSE",
    "[e2e][types][custom_sql_data_types][timestamp][catalog]") {
  // Given A procedure with TIMESTAMP_NTZ, TIMESTAMP_LTZ, TIMESTAMP_TZ, and TIMESTAMP arguments returning TIMESTAMP_TZ
  Connection conn(get_scratch_db_connection_string());
  const ProcedureSchema proc_schema(conn, "CSTPROCSCHEMA");
  conn.execute("ALTER SESSION SET TIMESTAMP_TYPE_MAPPING = TIMESTAMP_NTZ");
  conn.execute(
      "CREATE OR REPLACE PROCEDURE cstproc(ntzarg TIMESTAMP_NTZ, ltzarg TIMESTAMP_LTZ, tzarg TIMESTAMP_TZ, "
      "tsarg TIMESTAMP) RETURNS TIMESTAMP_TZ LANGUAGE SQL AS 'BEGIN RETURN NULL; END'");

  struct Case {
    const char* argument;
    SQLSMALLINT vendor_code;
    const char* type_name;
  };
  const Case cases[] = {{"NTZARG", SQL_SF_TIMESTAMP_NTZ, "TIMESTAMP_NTZ"},
                        {"LTZARG", SQL_SF_TIMESTAMP_LTZ, "TIMESTAMP_LTZ"},
                        {"TZARG", SQL_SF_TIMESTAMP_TZ, "TIMESTAMP_TZ"},
                        {"TSARG", SQL_SF_TIMESTAMP_NTZ, "TIMESTAMP_NTZ"}};

  for (const char* flag_state : kFlagStates) {
    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    for (const Case& test_case : cases) {
      INFO(test_case.argument << " ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state);

      // When SQLProcedureColumns is called for the argument
      const CatalogTypeInfo info = read_procedure_column_type(conn, proc_schema.name(), "CSTPROC", test_case.argument);

      // Then DATA_TYPE, SQL_DATA_TYPE, TYPE_NAME, and SQL_DATETIME_SUB match the flag state
      check_timestamp_catalog_type(info, flag_state, test_case.vendor_code, test_case.type_name);
    }

    INFO("RETURN_VALUE ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state);
    // When SQLProcedureColumns is called for the procedure return value
    const CatalogTypeInfo ret_info = read_procedure_return_type(conn, proc_schema.name(), "CSTPROC");

    // Then the scalar return value reports the timestamp catalog type metadata for the flag state
    check_timestamp_catalog_type(ret_info, flag_state, SQL_SF_TIMESTAMP_TZ, "TIMESTAMP_TZ");
  }
}

TEST_CASE("should report the vendor code of the mapped type for TIMESTAMP when TIMESTAMP_TYPE_MAPPING is mapping",
          "[e2e][types][custom_sql_data_types][timestamp]") {
  // Given Snowflake client is logged in
  Connection conn;

  // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE
  set_flag(conn, "TRUE");

  struct Case {
    const char* mapping;
    SQLSMALLINT vendor_code;
  };
  const Case cases[] = {{"TIMESTAMP_NTZ", SQL_SF_TIMESTAMP_NTZ},
                        {"TIMESTAMP_LTZ", SQL_SF_TIMESTAMP_LTZ},
                        {"TIMESTAMP_TZ", SQL_SF_TIMESTAMP_TZ}};

  for (const auto& test_case : cases) {
    INFO("TIMESTAMP_TYPE_MAPPING=" << test_case.mapping);

    // And Session parameter TIMESTAMP_TYPE_MAPPING is <mapping>
    conn.execute(std::string("ALTER SESSION SET TIMESTAMP_TYPE_MAPPING = ") + test_case.mapping);

    // When Query "SELECT '2024-01-02 03:04:05'::TIMESTAMP" is executed
    const auto stmt = conn.execute("SELECT '2024-01-02 03:04:05'::TIMESTAMP");

    // Then SQLDescribeCol DataType, SQL_DESC_CONCISE_TYPE, and SQL_DESC_TYPE are the mapped vendor code
    check_sql_type(read_sql_type_info(stmt, 1), {test_case.vendor_code, test_case.vendor_code, test_case.mapping});
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report ARRAY, OBJECT, and VARIANT result types for every metadata path when "
                 "ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][semi_structured]") {
  // Given A table with ARRAY, OBJECT, and VARIANT columns holding one row
  create_semi_structured_table(conn);

  for (const char* flag_state : kFlagStates) {
    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    for (const MetadataPath path : kMetadataPaths) {
      INFO("ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state << " via " << path_name(path));

      // When The columns are described through <path>
      const auto infos = describe_columns(conn, path, "ARR, OBJ, VAR", "CST_SEMI", 3);

      // Then The flag selects vendor codes 2003, 2004, and 2005 and leaves SQL_VARCHAR otherwise
      const bool on = flag_on(flag_state);
      const SQLSMALLINT arr = on ? SQL_SF_ARRAY : SQL_VARCHAR;
      const SQLSMALLINT obj = on ? SQL_SF_OBJECT : SQL_VARCHAR;
      const SQLSMALLINT var = on ? SQL_SF_VARIANT : SQL_VARCHAR;
      check_sql_type(infos[0], {arr, arr, "ARRAY"});
      check_sql_type(infos[1], {obj, obj, "STRUCT"});
      check_sql_type(infos[2], {var, var, "VARIANT"});
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report ARRAY, OBJECT, and VARIANT catalog types in SQLColumns when "
                 "ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][semi_structured][catalog]") {
  // Given A table with ARRAY, OBJECT, and VARIANT columns
  create_semi_structured_table(conn);

  struct Case {
    const char* column;
    SQLSMALLINT vendor_code;
  };
  const Case cases[] = {{"ARR", SQL_SF_ARRAY}, {"OBJ", SQL_SF_OBJECT}, {"VAR", SQL_SF_VARIANT}};

  for (const auto& test_case : cases) {
    INFO(test_case.column);

    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is FALSE
    set_flag(conn, "FALSE");

    // When SQLColumns is called for the column with the flag off and with the flag on
    const CatalogTypeInfo flag_false = read_catalog_type(conn, "CST_SEMI", test_case.column);
    set_flag(conn, "TRUE");
    const CatalogTypeInfo flag_true = read_catalog_type(conn, "CST_SEMI", test_case.column);

    // Then DATA_TYPE and SQL_DATA_TYPE are SQL_VARCHAR with the flag off
    CHECK(flag_false.data_type == SQL_VARCHAR);
    CHECK(flag_false.sql_data_type == SQL_VARCHAR);

    // And DATA_TYPE and SQL_DATA_TYPE are the vendor code with the flag on
    CHECK(flag_true.data_type == test_case.vendor_code);
    CHECK(flag_true.sql_data_type == test_case.vendor_code);

    // And TYPE_NAME does not depend on the flag
    CHECK(flag_true.type_name == flag_false.type_name);
  }
}

TEST_CASE(
    "should report structured ARRAY, OBJECT, and MAP result types when ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
    "TRUE or FALSE",
    "[e2e][types][custom_sql_data_types][structured]") {
  // Given Snowflake client is logged in
  Connection conn;

  const std::string source =
      "(SELECT [1, 2]::ARRAY(NUMBER) AS SARR, {'a': 1}::OBJECT(a NUMBER) AS SOBJ, "
      "{'k': 1}::MAP(VARCHAR, NUMBER) AS SMAP)";

  for (const char* flag_state : kFlagStates) {
    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    for (const MetadataPath path : kMetadataPaths) {
      INFO("ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state << " via " << path_name(path));

      // When Structured ARRAY, OBJECT, and MAP values are described through <path>
      const auto infos = describe_columns(conn, path, "SARR, SOBJ, SMAP", source, 3);

      // Then The structured types report the same codes as ARRAY and OBJECT
      const bool on = flag_on(flag_state);
      const SQLSMALLINT arr = on ? SQL_SF_ARRAY : SQL_VARCHAR;
      const SQLSMALLINT obj = on ? SQL_SF_OBJECT : SQL_VARCHAR;
      check_sql_type(infos[0], {arr, arr, "ARRAY"});
      check_sql_type(infos[1], {obj, obj, "STRUCT"});
      check_sql_type(infos[2], {obj, obj, "STRUCT"});
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should report the same scalar result and catalog types whether ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
                 "TRUE or FALSE",
                 "[e2e][types][custom_sql_data_types][scalar]") {
  // Given A table with NUMBER, FLOAT, VARCHAR, CHAR, BINARY, BOOLEAN, DATE, and TIME columns holding one row
  conn.execute(
      "CREATE TEMPORARY TABLE CST_SCALAR (NUM NUMBER(38,0), DEC NUMBER(10,2), FLT FLOAT, VC VARCHAR(20), "
      "CH CHAR(5), BIN BINARY(8), BOOL BOOLEAN, DT DATE, TM TIME)");
  conn.execute(
      "INSERT INTO CST_SCALAR SELECT 1, 1.25, 1.5, 'abc', 'xy', TO_BINARY('0102', 'HEX'), TRUE, '2024-01-02', "
      "'03:04:05'");
  const char* columns[] = {"NUM", "DEC", "FLT", "VC", "CH", "BIN", "BOOL", "DT", "TM"};
  const std::string select_list = "NUM, DEC, FLT, VC, CH, BIN, BOOL, DT, TM";

  for (const MetadataPath path : kMetadataPaths) {
    INFO("via " << path_name(path));

    // When The columns are described through <path> with the flag off and with the flag on
    set_flag(conn, "FALSE");
    const auto flag_false = describe_columns(conn, path, select_list, "CST_SCALAR", 9);
    set_flag(conn, "TRUE");
    const auto flag_true = describe_columns(conn, path, select_list, "CST_SCALAR", 9);

    // Then Every column reports the same SQL type and type name
    for (size_t i = 0; i < flag_false.size(); ++i) {
      INFO(columns[i]);
      check_same_sql_type(flag_true[i], flag_false[i]);
    }
  }

  for (const char* column : columns) {
    INFO("SQLColumns " << column);

    // When SQLColumns is called for each column with the flag off and with the flag on
    set_flag(conn, "FALSE");
    const CatalogTypeInfo flag_false = read_catalog_type(conn, "CST_SCALAR", column);
    set_flag(conn, "TRUE");
    const CatalogTypeInfo flag_true = read_catalog_type(conn, "CST_SCALAR", column);

    // Then DATA_TYPE, TYPE_NAME, and SQL_DATA_TYPE do not depend on the flag
    CHECK(flag_true.data_type == flag_false.data_type);
    CHECK(flag_true.type_name == flag_false.type_name);
    CHECK(flag_true.sql_data_type == flag_false.sql_data_type);
  }
}

TEST_CASE("should report the same VECTOR result type whether ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
          "[e2e][types][custom_sql_data_types][vector]") {
  // Given Snowflake client is logged in
  Connection conn;

  const std::string source = "(SELECT [1, 2, 3]::VECTOR(INT, 3) AS VI, [1.5, 2.5]::VECTOR(FLOAT, 2) AS VF)";

  for (const MetadataPath path : kMetadataPaths) {
    INFO("via " << path_name(path));

    // When INT and FLOAT vectors are described through <path> with the flag off and with the flag on
    set_flag(conn, "FALSE");
    const auto flag_false = describe_columns(conn, path, "VI, VF", source, 2);
    set_flag(conn, "TRUE");
    const auto flag_true = describe_columns(conn, path, "VI, VF", source, 2);

    // Then Both columns report the same SQL type and type name
    check_same_sql_type(flag_true[0], flag_false[0]);
    check_same_sql_type(flag_true[1], flag_false[1]);
  }
}

TEST_CASE("should report the same DECFLOAT result type whether ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE or FALSE",
          "[e2e][types][custom_sql_data_types][decfloat]") {
  // Given Snowflake client is logged in
  Connection conn;

  const std::string source = "(SELECT '1.5'::DECFLOAT AS DF)";

  for (const MetadataPath path : kMetadataPaths) {
    INFO("via " << path_name(path));

    // When A DECFLOAT value is described through <path> with the flag off and with the flag on
    set_flag(conn, "FALSE");
    const auto flag_false = describe_columns(conn, path, "DF", source, 1);
    set_flag(conn, "TRUE");
    const auto flag_true = describe_columns(conn, path, "DF", source, 1);

    // Then The column reports the same SQL type and type name
    check_same_sql_type(flag_true[0], flag_false[0]);
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should fetch vendor-coded timestamp columns as SQL_C_DEFAULT when ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
                 "TRUE",
                 "[e2e][types][custom_sql_data_types][timestamp][conversion][default]") {
  // Given A table with TIMESTAMP_NTZ, TIMESTAMP_LTZ, and TIMESTAMP_TZ columns holding one row
  create_timestamp_table(conn);

  // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE
  set_flag(conn, "TRUE");

  // When Each column is fetched as SQL_C_DEFAULT and as SQL_C_TYPE_TIMESTAMP
  const auto stmt = conn.execute_fetch("SELECT NTZ, NTZ, LTZ, LTZ, TZ, TZ FROM CST_TS");

  // Then SQL_C_DEFAULT returns the same SQL_TIMESTAMP_STRUCT as SQL_C_TYPE_TIMESTAMP
  // And The TIMESTAMP_NTZ value is 2024-01-02 03:04:05.123456789
  for (SQLUSMALLINT col = 1; col <= 5; col += 2) {
    INFO("column " << col);
    unsigned char buffer[64];
    std::memset(buffer, 0xFF, sizeof(buffer));
    SQLLEN indicator = -999;
    SQLRETURN ret = SQLGetData(stmt.getHandle(), col, SQL_C_DEFAULT, buffer, sizeof(buffer), &indicator);
    OLD_DRIVER_ONLY("BD#custom-sql-data-types-timestamp-default-c-type") {
      CHECK_THAT(OdbcResult(ret, stmt),
                 OdbcMatchers::IsError() && OdbcMatchers::HasSqlState("HY000") && OdbcMatchers::HasNativeError(40620));
    }
    NEW_DRIVER_ONLY("BD#custom-sql-data-types-timestamp-default-c-type") {
      REQUIRE_ODBC(ret, stmt);
      CHECK(indicator == static_cast<SQLLEN>(sizeof(SQL_TIMESTAMP_STRUCT)));

      SQL_TIMESTAMP_STRUCT expected;
      std::memset(&expected, 0xFF, sizeof(expected));
      SQLLEN expected_indicator = -999;
      ret = SQLGetData(stmt.getHandle(), static_cast<SQLUSMALLINT>(col + 1), SQL_C_TYPE_TIMESTAMP, &expected,
                       sizeof(expected), &expected_indicator);
      REQUIRE_ODBC(ret, stmt);
      REQUIRE(expected_indicator == static_cast<SQLLEN>(sizeof(SQL_TIMESTAMP_STRUCT)));

      SQL_TIMESTAMP_STRUCT actual;
      std::memcpy(&actual, buffer, sizeof(actual));
      CHECK(actual.year == expected.year);
      CHECK(actual.month == expected.month);
      CHECK(actual.day == expected.day);
      CHECK(actual.hour == expected.hour);
      CHECK(actual.minute == expected.minute);
      CHECK(actual.second == expected.second);
      CHECK(actual.fraction == expected.fraction);

      if (col == 1) {
        CHECK(actual.year == 2024);
        CHECK(actual.month == 1);
        CHECK(actual.day == 2);
        CHECK(actual.hour == 3);
        CHECK(actual.minute == 4);
        CHECK(actual.second == 5);
        CHECK(actual.fraction == 123456789u);
      }
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should fetch SQL_SF_ARRAY, SQL_SF_OBJECT, SQL_SF_VARIANT, and GeoJSON columns as SQL_C_DEFAULT "
                 "character data when ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE",
                 "[e2e][types][custom_sql_data_types][semi_structured][conversion][default]") {
  // Given A table with ARRAY, OBJECT, and VARIANT columns and a table with a GEOGRAPHY column
  create_semi_structured_table(conn);
  create_geo_table(conn);

  // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE and GEOGRAPHY_OUTPUT_FORMAT is GeoJSON
  set_flag(conn, "TRUE");
  set_geo_output_format(conn, "GeoJSON");

  // When Each column is fetched as SQL_C_DEFAULT and as SQL_C_CHAR
  const auto stmt =
      conn.execute_fetch("SELECT ARR, ARR, OBJ, OBJ, VAR, VAR, GEOG, GEOG FROM CST_SEMI CROSS JOIN CST_GEO");

  // Then SQL_C_DEFAULT returns the same characters as SQL_C_CHAR
  for (SQLUSMALLINT col = 1; col <= 7; col += 2) {
    INFO("column " << col);
    char buffer[512];
    std::memset(buffer, 0xFF, sizeof(buffer));
    SQLLEN indicator = -999;
    SQLRETURN ret = SQLGetData(stmt.getHandle(), col, SQL_C_DEFAULT, buffer, sizeof(buffer), &indicator);
    REQUIRE_ODBC(ret, stmt);
    REQUIRE(indicator > 0);
    REQUIRE(static_cast<size_t>(indicator) < sizeof(buffer));
    const std::string expected = get_data<SQL_C_CHAR>(stmt, static_cast<SQLUSMALLINT>(col + 1));
    CHECK(std::string(buffer, static_cast<size_t>(indicator)) == expected);
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should fetch text GEOGRAPHY and GEOMETRY as SQL_C_CHAR and SQL_C_WCHAR when "
                 "ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE",
                 "[e2e][types][custom_sql_data_types][geography][geometry][conversion][char]") {
  // Given A table with a GEOGRAPHY and a GEOMETRY column holding one row
  create_geo_table(conn);

  // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE
  set_flag(conn, "TRUE");

  struct TextCase {
    const char* format;
    const char* geography;
    const char* geometry;
  };
  const TextCase cases[] = {
      {"WKT", "POINT(-122.35 37.55)", "POINT(1820.12 890.56)"},
      {"EWKT", "SRID=4326;POINT(-122.35 37.55)", "SRID=0;POINT(1820.12 890.56)"},
  };

  for (const TextCase& test_case : cases) {
    INFO(test_case.format);

    // And GEOGRAPHY_OUTPUT_FORMAT and GEOMETRY_OUTPUT_FORMAT are <format>
    set_geo_output_format(conn, test_case.format);

    // When Each column is fetched as SQL_C_CHAR and as SQL_C_WCHAR
    const auto stmt = conn.execute_fetch("SELECT GEOG, GEOG, GEOM, GEOM FROM CST_GEO");

    // Then Both fetches return the exact point text
    const std::pair<SQLUSMALLINT, const char*> expected[] = {{1, test_case.geography}, {3, test_case.geometry}};
    for (const auto& [col, text] : expected) {
      INFO("column " << col);
      const std::string narrow = get_data<SQL_C_CHAR>(stmt, col);
      CHECK(narrow == text);
      const std::u32string wide = check_wchar_success(stmt, static_cast<SQLUSMALLINT>(col + 1));
      CHECK(sf::wide::utf32_to_utf8(wide) == narrow);
    }
  }
}

TEST_CASE_METHOD(ConnSchemaFixture,
                 "should fetch binary GEOGRAPHY and GEOMETRY as SQL_C_BINARY when ODBC_USE_CUSTOM_SQL_DATA_TYPES is "
                 "TRUE",
                 "[e2e][types][custom_sql_data_types][geography][geometry][conversion][binary]") {
  // Given A table with a GEOGRAPHY and a GEOMETRY column holding one row
  create_geo_table(conn);

  // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is TRUE
  set_flag(conn, "TRUE");

  struct BinaryCase {
    const char* format;
    size_t size;
    uint32_t geometry_type;
  };
  const BinaryCase cases[] = {{"WKB", 21, 0x00000001}, {"EWKB", 25, 0x20000001}};

  for (const BinaryCase& test_case : cases) {
    INFO(test_case.format);

    // And GEOGRAPHY_OUTPUT_FORMAT and GEOMETRY_OUTPUT_FORMAT are <format>
    set_geo_output_format(conn, test_case.format);

    // When Each column is fetched as SQL_C_BINARY
    const auto stmt = conn.execute_fetch("SELECT GEOG, GEOM FROM CST_GEO");

    // Then Each fetch returns a little-endian point with the format's size and geometry type
    for (SQLUSMALLINT col = 1; col <= 2; ++col) {
      INFO("column " << col);
      const auto bytes = fetch_binary(stmt, col);
      REQUIRE(bytes.size() == test_case.size);
      CHECK(bytes[0] == 0x01);
      const uint32_t geometry_type = static_cast<uint32_t>(bytes[1]) | (static_cast<uint32_t>(bytes[2]) << 8) |
                                     (static_cast<uint32_t>(bytes[3]) << 16) | (static_cast<uint32_t>(bytes[4]) << 24);
      CHECK(geometry_type == test_case.geometry_type);
    }
  }
}

TEST_CASE("should report standard types when ODBC_USE_CUSTOM_SQL_DATA_TYPES is not set",
          "[e2e][types][custom_sql_data_types][lifecycle]") {
  // Given Snowflake client is logged in without setting ODBC_USE_CUSTOM_SQL_DATA_TYPES
  Connection conn;
  conn.execute("ALTER SESSION SET GEOGRAPHY_OUTPUT_FORMAT = 'GeoJSON'");

  // When Query "SELECT '2024-01-02'::TIMESTAMP_LTZ, ARRAY_CONSTRUCT(1), TO_GEOGRAPHY('POINT(1 2)')" is executed
  const auto stmt = conn.execute("SELECT '2024-01-02'::TIMESTAMP_LTZ, ARRAY_CONSTRUCT(1), TO_GEOGRAPHY('POINT(1 2)')");

  // Then The columns report SQL_TYPE_TIMESTAMP, SQL_VARCHAR, and SQL_VARCHAR
  check_sql_type(read_sql_type_info(stmt, 1),
                 {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_LTZ")});
  check_sql_type(read_sql_type_info(stmt, 2), {SQL_VARCHAR, SQL_VARCHAR, "ARRAY"});
  check_sql_type(read_sql_type_info(stmt, 3), {SQL_VARCHAR, SQL_VARCHAR, "GEOGRAPHY"});
}

TEST_CASE("should follow ODBC_USE_CUSTOM_SQL_DATA_TYPES when it is toggled on one connection",
          "[e2e][types][custom_sql_data_types][lifecycle]") {
  // Given Snowflake client is logged in
  Connection conn;

  for (const char* flag_state : {"TRUE", "FALSE", "TRUE"}) {
    INFO("ODBC_USE_CUSTOM_SQL_DATA_TYPES=" << flag_state);

    // And Session parameter ODBC_USE_CUSTOM_SQL_DATA_TYPES is <flag_state>
    set_flag(conn, flag_state);

    // When Query "SELECT '2024-01-02'::TIMESTAMP_LTZ" is executed
    const auto stmt = conn.execute("SELECT '2024-01-02'::TIMESTAMP_LTZ");

    // Then The column reports the code that matches the current flag
    if (flag_on(flag_state)) {
      check_sql_type(read_sql_type_info(stmt, 1), {SQL_SF_TIMESTAMP_LTZ, SQL_SF_TIMESTAMP_LTZ, "TIMESTAMP_LTZ"});
    } else {
      check_sql_type(read_sql_type_info(stmt, 1),
                     {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_LTZ")});
    }
  }
}

TEST_CASE("should report standard types when ODBC_USE_CUSTOM_SQL_DATA_TYPES is set only in the connection string",
          "[e2e][types][custom_sql_data_types][lifecycle]") {
  // Given Snowflake client is logged in with ODBC_USE_CUSTOM_SQL_DATA_TYPES=TRUE in the connection string
  Connection conn(get_connection_string() + "ODBC_USE_CUSTOM_SQL_DATA_TYPES=TRUE;");

  // When Query "SHOW PARAMETERS LIKE 'ODBC_USE_CUSTOM_SQL_DATA_TYPES' IN SESSION" is executed
  const auto params = conn.execute_fetch("SHOW PARAMETERS LIKE 'ODBC_USE_CUSTOM_SQL_DATA_TYPES' IN SESSION");
  const std::string session_value = get_data<SQL_C_CHAR>(params, 2);

  // And Query "SELECT '2024-01-02'::TIMESTAMP_LTZ" is executed
  const auto stmt = conn.execute("SELECT '2024-01-02'::TIMESTAMP_LTZ");

  // Then The session parameter is still false
  CHECK(session_value == "false");

  // And The column reports SQL_TYPE_TIMESTAMP
  check_sql_type(read_sql_type_info(stmt, 1),
                 {SQL_TYPE_TIMESTAMP, SQL_DATETIME, flag_off_timestamp_type_name("TIMESTAMP_LTZ")});
}
