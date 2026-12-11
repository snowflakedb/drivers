#include <sql.h>
#include <sqlext.h>
#include <sqltypes.h>

#include <cstring>
#include <string>

#include <catch2/catch_test_macros.hpp>
#include <catch2/generators/catch_generators.hpp>

#include "Connection.hpp"
#include "ODBCFixtures.hpp"
#include "ReadOnlyDbFixture.hpp"
#include "compatibility.hpp"
#include "database_cleanup.hpp"
#include "get_data.hpp"
#include "get_diag_rec.hpp"
#include "odbc_cast.hpp"
#include "sf_odbc.h"
#include "test_macros.hpp"

// ============================================================================
// SQL_ATTR_ACCESS_MODE (101) — advisory, no connection needed
// ============================================================================

TEST_CASE("should set and get SQL_ATTR_ACCESS_MODE", "[odbc-api][conn_attr][access_mode]") {
  // Given An allocated but unconnected DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_ACCESS_MODE is set to each supported value
  const SQLULEN expected_mode = GENERATE(SQL_MODE_READ_WRITE, SQL_MODE_READ_ONLY);
  ret = SQLSetConnectAttr(dbc.getHandle(), SQL_ATTR_ACCESS_MODE, reinterpret_cast<SQLPOINTER>(expected_mode), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // Then Getting the attribute should return the value that was set
  SQLULEN mode = 99;
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_ACCESS_MODE, &mode, 0, nullptr);
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(mode == expected_mode);
}

// ============================================================================
// SQL_ATTR_TXN_ISOLATION (108)
// ============================================================================

TEST_CASE("should substitute SQL_TXN_SERIALIZABLE with READ COMMITTED and 01S02",
          "[odbc-api][conn_attr][txn_isolation][warning][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_TXN_ISOLATION is set to SQL_TXN_SERIALIZABLE
  SQLRETURN ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_TXN_ISOLATION,
                                    reinterpret_cast<SQLPOINTER>(SQL_TXN_SERIALIZABLE), SQL_IS_UINTEGER);

  // Then The old driver accepts it, and the new driver substitutes READ COMMITTED with 01S02
  OLD_DRIVER_ONLY("BD#txn-serializable-substituted-read-committed") { REQUIRE(ret == SQL_SUCCESS); }
  NEW_DRIVER_ONLY("BD#txn-serializable-substituted-read-committed") {
    REQUIRE_EXPECTED_WARNING(ret, "01S02", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
  }

  SQLULEN isolation = 99;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_TXN_ISOLATION, &isolation, 0, nullptr);
  REQUIRE(ret == SQL_SUCCESS);
  OLD_DRIVER_ONLY("BD#txn-serializable-substituted-read-committed") { CHECK(isolation == SQL_TXN_SERIALIZABLE); }
  NEW_DRIVER_ONLY("BD#txn-serializable-substituted-read-committed") { CHECK(isolation == SQL_TXN_READ_COMMITTED); }
}

// ============================================================================
// SQL_ATTR_CONNECTION_DEAD (1209) — read-only
// ============================================================================

TEST_CASE("should return SQL_CD_TRUE after disconnect", "[odbc-api][conn_attr][connection_dead][connecting]") {
  // Given A DBC handle that was connected then disconnected
  std::string connection_string = get_connection_string();
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // Connect
  ret = SQLDriverConnect(dbc.getHandle(), nullptr, reinterpret_cast<SQLCHAR*>(connection_string.data()), SQL_NTS,
                         nullptr, 0, nullptr, SQL_DRIVER_NOPROMPT);
  REQUIRE(SQL_SUCCEEDED(ret));

  // Verify connected (CD_FALSE) — use CHECK (non-fatal) so SQLDisconnect still runs on failure
  SQLULEN dead = 99;
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_CONNECTION_DEAD, &dead, 0, nullptr);
  CHECK(ret == SQL_SUCCESS);
  CHECK(dead == SQL_CD_FALSE);

  // Disconnect
  ret = SQLDisconnect(dbc.getHandle());
  REQUIRE(ret == SQL_SUCCESS);

  // When SQL_ATTR_CONNECTION_DEAD is queried after disconnect
  dead = 99;
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_CONNECTION_DEAD, &dead, 0, nullptr);

  // Then the driver must return SQL_CD_TRUE.
  // Note: Some Driver Managers (both Windows and unixODBC) may intercept
  // SQLGetConnectAttr after SQLDisconnect and return SQL_ERROR (HY010 or 08003)
  // instead of forwarding the call to our driver. We accept either outcome.
  if (SQL_SUCCEEDED(ret)) {
    OLD_IODBC_ONLY("BD#64") {
      // The old driver caches the connection state lazily and continues to
      //   report SQL_CD_FALSE after SQLDisconnect under iODBC (it only flips
      //   on the next failed roundtrip). The new driver flips synchronously.
      CHECK(dead == SQL_CD_FALSE);
    }
    else {
      CHECK(dead == SQL_CD_TRUE);
    }
  } else {
    // Validate that the failure is for an expected reason: HY010 (function sequence error)
    // or 08003 (connection not open), depending on the DM.
    SQLCHAR sqlstate[6] = {};
    SQLRETURN diag_ret = SQLGetDiagRec(SQL_HANDLE_DBC, dbc.getHandle(), 1, sqlstate, nullptr, nullptr, 0, nullptr);
    CHECK(SQL_SUCCEEDED(diag_ret));
    std::string state(reinterpret_cast<const char*>(sqlstate));
    CHECK((state == "HY010" || state == "08003"));
  }
}

TEST_CASE("should return SQL_CD_FALSE when connected", "[odbc-api][conn_attr][connection_dead][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_CONNECTION_DEAD is queried
  SQLULEN dead = 99;
  SQLRETURN ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CONNECTION_DEAD, &dead, 0, nullptr);

  // Then It should return SQL_CD_FALSE (0 = alive)
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(dead == SQL_CD_FALSE);
}

TEST_CASE("should reject set on SQL_ATTR_CONNECTION_DEAD with HY092",
          "[odbc-api][conn_attr][connection_dead][error][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When Attempting to set SQL_ATTR_CONNECTION_DEAD
  SQLRETURN ret =
      SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CONNECTION_DEAD, reinterpret_cast<SQLPOINTER>(0), 0);

  // Then It should return SQL_ERROR with SQLSTATE HY092
  REQUIRE_EXPECTED_ERROR(ret, "HY092", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
}

// ============================================================================
// SQL_ATTR_AUTO_IPD (10001) — read-only
// ============================================================================

// Note: SQLGetConnectAttr(SQL_ATTR_AUTO_IPD) is intercepted by both the Windows
// DM and unixODBC, which return their own cached value rather than calling the
// driver. The getter is therefore not testable through the Driver Manager.

TEST_CASE("should reject set on SQL_ATTR_AUTO_IPD with HY092", "[odbc-api][conn_attr][auto_ipd][error][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When Attempting to set SQL_ATTR_AUTO_IPD
  SQLRETURN ret =
      SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTO_IPD, reinterpret_cast<SQLPOINTER>(SQL_TRUE), 0);

  // Then It should return SQL_ERROR with SQLSTATE HY092
  REQUIRE_EXPECTED_ERROR(ret, "HY092", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
}

// ============================================================================
// SQL_ATTR_PACKET_SIZE (112) — pre-connect only
// ============================================================================

TEST_CASE("should set and get SQL_ATTR_PACKET_SIZE before connect", "[odbc-api][conn_attr][packet_size]") {
  // Given An allocated but unconnected DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_PACKET_SIZE is set before connecting
  ret = SQLSetConnectAttr(dbc.getHandle(), SQL_ATTR_PACKET_SIZE, reinterpret_cast<SQLPOINTER>(4096), 0);

  NON_IODBC {
    // And the set succeeds and the value round-trips on GET
    // unixODBC / Windows DM forward the set immediately; round-trip the value via GET.
    REQUIRE(ret == SQL_SUCCESS);
    SQLULEN size = 0;
    ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_PACKET_SIZE, &size, 0, nullptr);
    REQUIRE(ret == SQL_SUCCESS);
    CHECK(size == 4096);
  }
  IODBC_ONLY {
    // And the iODBC DM caches SQL_ATTR_PACKET_SIZE locally on the unconnected
    //   handle and returns SQL_SUCCESS without forwarding to the driver. The
    //   value is not round-tripped back via GET because iODBC does not expose
    //   the cached value on an unconnected handle, so only the SET return code
    //   is asserted here.
    REQUIRE(ret == SQL_SUCCESS);
  }
}

// ============================================================================
// SQL_ATTR_QUIET_MODE (111) — window handle pointer
// ============================================================================

TEST_CASE("should set and get SQL_ATTR_QUIET_MODE", "[odbc-api][conn_attr][quiet_mode]") {
  // Given An allocated DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_QUIET_MODE is set to a pointer value
  SQLPOINTER hwnd = sqlptr_value(0xDEADBEEFULL);
  ret = SQLSetConnectAttr(dbc.getHandle(), SQL_ATTR_QUIET_MODE, hwnd, 0);

  NON_IODBC {
    // And the set succeeds and the pointer round-trips on GET
    // unixODBC / Windows DM accept the set and round-trip the pointer.
    REQUIRE(ret == SQL_SUCCESS);
    SQLPOINTER result = nullptr;
    ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_QUIET_MODE, &result, 0, nullptr);
    REQUIRE(ret == SQL_SUCCESS);
    CHECK(result == hwnd);
  }
  IODBC_ONLY {
    // And the iODBC DM caches SQL_ATTR_QUIET_MODE locally on the unconnected
    //   handle and returns SQL_SUCCESS without forwarding to the driver
    REQUIRE(ret == SQL_SUCCESS);
  }
}

// ============================================================================
// SQL_ATTR_CURRENT_CATALOG (109) — requires connection
// ============================================================================

TEST_CASE("should get SQL_ATTR_CURRENT_CATALOG when connected", "[odbc-api][conn_attr][current_catalog][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_CURRENT_CATALOG is queried
  char catalog[256] = {};
  SQLINTEGER catalog_len = 0;
  SQLRETURN ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, catalog,
                                    sizeof(catalog), &catalog_len);

  // Then It should return the active database name
  REQUIRE(SQL_SUCCEEDED(ret));
  CHECK(catalog_len > 0);
  CHECK(std::string(catalog).length() > 0);
}

TEST_CASE("should return 08003 for SQL_ATTR_CURRENT_CATALOG when not connected",
          "[odbc-api][conn_attr][current_catalog][error]") {
  // Given An unconnected DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_CURRENT_CATALOG is queried without a connection
  char catalog[256] = {};
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_CURRENT_CATALOG, catalog, sizeof(catalog), nullptr);

  // Then It should return SQL_ERROR with SQLSTATE 08003
  REQUIRE_EXPECTED_ERROR(ret, "08003", dbc.getHandle(), SQL_HANDLE_DBC);
}

TEST_CASE("should set SQL_ATTR_CURRENT_CATALOG to current value successfully",
          "[odbc-api][conn_attr][current_catalog][connecting]") {
  // Given A connected DBC handle with a known current catalog
  Connection conn;
  char initial_catalog[256] = {};
  SQLINTEGER initial_len = 0;
  SQLRETURN ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, initial_catalog,
                                    sizeof(initial_catalog), &initial_len);
  REQUIRE(SQL_SUCCEEDED(ret));
  REQUIRE(initial_len > 0);

  // When SQL_ATTR_CURRENT_CATALOG is set to the catalog the connection already uses
  ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG,
                          reinterpret_cast<SQLPOINTER>(initial_catalog), SQL_NTS);

  // Then it should succeed and the catalog should remain the same
  REQUIRE(SQL_SUCCEEDED(ret));
  char result_catalog[256] = {};
  SQLINTEGER result_len = 0;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, result_catalog,
                          sizeof(result_catalog), &result_len);
  REQUIRE(SQL_SUCCEEDED(ret));
  CHECK(std::string(result_catalog) == std::string(initial_catalog));

  // And the server reports the same catalog
  char db_from_server[256];
  std::memset(db_from_server, 0xFF, sizeof(db_from_server));
  SQLLEN cb = 0;
  auto stmt = conn.execute_fetch("SELECT CURRENT_DATABASE()");
  REQUIRE(SQL_SUCCEEDED(SQLGetData(stmt.getHandle(), 1, SQL_C_CHAR, db_from_server, sizeof(db_from_server), &cb)));
  REQUIRE(cb != SQL_NULL_DATA);
  CHECK(std::string(db_from_server) == std::string(initial_catalog));
}

#if !defined(_WIN32)
// The Windows Driver Manager intercepts SQL_ATTR_CURRENT_CATALOG set calls and
// stores the value without calling the driver, returning SQL_SUCCESS regardless
// of whether the catalog exists. This test can only run on non-Windows platforms
// where the DM passes the call through to our driver.
TEST_CASE("should return 3D000 when setting SQL_ATTR_CURRENT_CATALOG to nonexistent database",
          "[odbc-api][conn_attr][current_catalog][error][connecting]") {
  // Old driver executes USE "<db>" via Simba SDK but does not map the failure to 3D000.
  SKIP_OLD_DRIVER("SNOW-3235552",
                  "Old driver does not map invalid catalog to 3D000; Simba framework returns HY000/42000");

  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_CURRENT_CATALOG is set to a database that does not exist
  char bad_catalog[] = "NONEXISTENT_DATABASE_XYZZY_ODBC_TEST";
  SQLRETURN ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG,
                                    reinterpret_cast<SQLPOINTER>(bad_catalog), SQL_NTS);

  // And the driver round-trips the set to the server, the server rejects
  //   the nonexistent catalog, and the driver maps that to SQLSTATE 3D000
  REQUIRE_EXPECTED_ERROR(ret, "3D000", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
}
#endif  // !defined(_WIN32)

#if !defined(_WIN32)
// The Windows Driver Manager stores SQL_ATTR_CURRENT_CATALOG without calling the driver, so these
// tests only exercise the driver on platforms where the call is passed through.
namespace {

constexpr auto kNullValue = "<NULL>";

std::string session_value(Connection& conn, const std::string& sql) {
  auto stmt = conn.execute_fetch(sql);
  return get_data_optional<SQL_C_CHAR>(stmt, 1).value_or(kNullValue);
}

std::string current_database(Connection& conn) { return session_value(conn, "SELECT CURRENT_DATABASE()"); }

std::string current_schema(Connection& conn) { return session_value(conn, "SELECT CURRENT_SCHEMA()"); }

SQLRETURN set_current_catalog(Connection& conn, const std::string& catalog) {
  return SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, sqlchar(catalog.c_str()),
                           SQL_NTS);
}

std::string execute_sqlstate(Connection& conn, const std::string& sql) {
  auto stmt = conn.createStatement();
  SQLRETURN ret = SQLExecDirect(stmt.getHandle(), sqlchar(sql.c_str()), SQL_NTS);
  return SQL_SUCCEEDED(ret) ? std::string() : get_sqlstate(stmt);
}

void require_readonly_db_ready(Connection& conn) {
  auto stmt = conn.createStatement();
  require_readonly_db_provisioned(stmt.getHandle());
}

std::string create_transient_database(Connection& admin) {
  const std::string database = unique_ident("ODBC_SCHEMA_RETENTION_");
  const std::string create_state =
      execute_sqlstate(admin, "CREATE TRANSIENT DATABASE " + database + " DATA_RETENTION_TIME_IN_DAYS = 0");
  if (create_state == "42501") {
    SKIP("CREATE DATABASE is not permitted for this role");
  }
  REQUIRE(create_state == "");
  return database;
}

std::string quoted_or_empty(const std::string& name) { return name == kNullValue ? std::string() : "\"" + name + "\""; }

}  // namespace

TEST_CASE("should keep the login schema when SQL_ATTR_CURRENT_CATALOG is set to the connection database",
          "[odbc-api][conn_attr][current_catalog][schema_retention][connecting]") {
  // Given A connection whose DSN selects a non-default database and schema
  Connection conn(get_readonly_db_connection_string());
  require_readonly_db_ready(conn);
  REQUIRE(current_schema(conn) == READONLY_SCHEMA_NAME);

  // When SQL_ATTR_CURRENT_CATALOG is set to the database the connection logged in to
  SQLRETURN ret = set_current_catalog(conn, READONLY_DB_NAME);

  // Then The database and the login schema are unchanged
  REQUIRE_ODBC(ret, conn.handleWrapper());
  CHECK(current_database(conn) == READONLY_DB_NAME);
  CHECK(current_schema(conn) == READONLY_SCHEMA_NAME);
}

TEST_CASE("should not carry the schema over when SQL_ATTR_CURRENT_CATALOG is set to a different database",
          "[odbc-api][conn_attr][current_catalog][schema_retention][connecting]") {
  // Given A connection whose DSN selects a non-default database and schema
  Connection conn(get_readonly_db_connection_string());
  require_readonly_db_ready(conn);

  // When SQL_ATTR_CURRENT_CATALOG is set to another database
  SQLRETURN ret = set_current_catalog(conn, SCRATCH_DB_NAME);

  // Then The session moves to that database and its default schema
  REQUIRE_ODBC(ret, conn.handleWrapper());
  REQUIRE(current_database(conn) == SCRATCH_DB_NAME);
  CHECK(current_schema(conn) == "PUBLIC");
}

TEST_CASE("should restore the login schema when SQL_ATTR_CURRENT_CATALOG is set back to the connection database",
          "[odbc-api][conn_attr][current_catalog][schema_retention][connecting]") {
  // Given A connection that switched to another database
  Connection conn(get_readonly_db_connection_string());
  require_readonly_db_ready(conn);
  REQUIRE_ODBC(set_current_catalog(conn, SCRATCH_DB_NAME), conn.handleWrapper());
  REQUIRE(current_database(conn) == SCRATCH_DB_NAME);

  // When SQL_ATTR_CURRENT_CATALOG is set back to the database the connection logged in to
  SQLRETURN ret = set_current_catalog(conn, READONLY_DB_NAME);

  // Then The login schema is selected again
  REQUIRE_ODBC(ret, conn.handleWrapper());
  CHECK(current_database(conn) == READONLY_DB_NAME);
  CHECK(current_schema(conn) == READONLY_SCHEMA_NAME);
}

TEST_CASE(
    "should keep the DSN schema on a database without a PUBLIC schema when SQL_ATTR_CURRENT_CATALOG is set to the "
    "connection database",
    "[odbc-api][conn_attr][current_catalog][schema_retention][connecting]") {
  // Given A database whose only schema is DBO
  Connection admin;
  const std::string original = current_database(admin);
  const std::string database = create_transient_database(admin);
  DropDatabase drop{admin, quoted_or_empty(original), database};
  REQUIRE(execute_sqlstate(admin, "DROP SCHEMA " + database + ".PUBLIC") == "");
  REQUIRE(execute_sqlstate(admin, "CREATE SCHEMA " + database + ".DBO") == "");
  REQUIRE(execute_sqlstate(admin, "CREATE TABLE " + database + ".DBO.SEIKYUU (ID INT)") == "");

  // And A connection whose DSN selects that database and schema
  Connection conn(get_db_connection_string(database.c_str(), "DBO"));
  REQUIRE(current_schema(conn) == "DBO");

  // When SQL_ATTR_CURRENT_CATALOG is set to that database
  SQLRETURN ret = set_current_catalog(conn, database);

  // Then The DSN schema is still selected and unqualified names resolve in it
  REQUIRE_ODBC(ret, conn.handleWrapper());
  CHECK(current_database(conn) == database);
  CHECK(current_schema(conn) == "DBO");
  CHECK(session_value(conn, "SELECT COUNT(*) FROM SEIKYUU") == "0");
}

TEST_CASE("should fall back to the default schema when the login schema no longer exists",
          "[odbc-api][conn_attr][current_catalog][schema_retention][connecting]") {
  // Given A connection whose DSN schema was dropped after login
  Connection admin;
  const std::string original = current_database(admin);
  const std::string database = create_transient_database(admin);
  DropDatabase drop{admin, quoted_or_empty(original), database};
  REQUIRE(execute_sqlstate(admin, "CREATE SCHEMA " + database + ".DBO") == "");
  Connection conn(get_db_connection_string(database.c_str(), "DBO"));
  REQUIRE(current_schema(conn) == "DBO");
  REQUIRE(execute_sqlstate(admin, "DROP SCHEMA " + database + ".DBO") == "");

  // When SQL_ATTR_CURRENT_CATALOG is set to the database the connection logged in to
  SQLRETURN ret = set_current_catalog(conn, database);

  // Then The old driver fails with the server SQLSTATE 02000, and the new driver selects the database with its
  //   default schema
  OLD_DRIVER_ONLY("BD#current-catalog-ignores-missing-login-schema") {
    REQUIRE_EXPECTED_ERROR(ret, "02000", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
  }
  NEW_DRIVER_ONLY("BD#current-catalog-ignores-missing-login-schema") {
    REQUIRE_ODBC(ret, conn.handleWrapper());
    CHECK(current_database(conn) == database);
    CHECK(current_schema(conn) == "PUBLIC");
  }
}

TEST_CASE("should fail when the login database no longer exists",
          "[odbc-api][conn_attr][current_catalog][schema_retention][error][connecting]") {
  // Given A connection whose DSN database was dropped after login
  Connection admin;
  const std::string original = current_database(admin);
  const std::string database = create_transient_database(admin);
  DropDatabase drop{admin, quoted_or_empty(original), database};
  REQUIRE(execute_sqlstate(admin, "CREATE SCHEMA " + database + ".DBO") == "");
  Connection conn(get_db_connection_string(database.c_str(), "DBO"));
  REQUIRE(current_schema(conn) == "DBO");
  REQUIRE(execute_sqlstate(admin, "DROP DATABASE " + database) == "");

  // When SQL_ATTR_CURRENT_CATALOG is set to the database the connection logged in to
  SQLRETURN ret = set_current_catalog(conn, database);

  // Then It fails
  OLD_DRIVER_ONLY("BD#current-catalog-missing-database-reports-3d000") {
    // And the SQLSTATE is the server's 02000
    REQUIRE_EXPECTED_ERROR(ret, "02000", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
  }
  NEW_DRIVER_ONLY("BD#current-catalog-missing-database-reports-3d000") {
    // And the SQLSTATE is 3D000, the ODBC state for an invalid catalog name
    REQUIRE_EXPECTED_ERROR(ret, "3D000", conn.handleWrapper().getHandle(), SQL_HANDLE_DBC);
  }
}
#endif  // !defined(_WIN32)

// ============================================================================
// SQL_ATTR_AUTOCOMMIT (102) — default state
// ============================================================================

TEST_CASE("should get SQL_ATTR_AUTOCOMMIT default as SQL_AUTOCOMMIT_ON", "[odbc-api][conn_attr][autocommit]") {
  // Given An allocated DBC handle (not connected)
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_AUTOCOMMIT is queried
  SQLULEN autocommit = 99;
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_AUTOCOMMIT, &autocommit, 0, nullptr);

  // Then It should return SQL_AUTOCOMMIT_ON by default
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(autocommit == SQL_AUTOCOMMIT_ON);
}

TEST_CASE("should set SQL_ATTR_AUTOCOMMIT to OFF on a live connection",
          "[odbc-api][conn_attr][autocommit][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_AUTOCOMMIT is set to OFF
  SQLRETURN ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTOCOMMIT,
                                    reinterpret_cast<SQLPOINTER>(SQL_AUTOCOMMIT_OFF), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // Then Getting the attribute should return SQL_AUTOCOMMIT_OFF
  SQLULEN autocommit = 99;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTOCOMMIT, &autocommit, 0, nullptr);
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(autocommit == SQL_AUTOCOMMIT_OFF);
}

TEST_CASE("should set SQL_ATTR_AUTOCOMMIT back to ON on a live connection",
          "[odbc-api][conn_attr][autocommit][connecting]") {
  // Given A connected DBC handle with autocommit explicitly disabled first
  Connection conn;
  SQLRETURN ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTOCOMMIT,
                                    reinterpret_cast<SQLPOINTER>(SQL_AUTOCOMMIT_OFF), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // When SQL_ATTR_AUTOCOMMIT is restored to ON
  ret = SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTOCOMMIT,
                          reinterpret_cast<SQLPOINTER>(SQL_AUTOCOMMIT_ON), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // Then Getting the attribute should return SQL_AUTOCOMMIT_ON
  SQLULEN autocommit = 99;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_AUTOCOMMIT, &autocommit, 0, nullptr);
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(autocommit == SQL_AUTOCOMMIT_ON);
}

// ============================================================================
// SQL_ATTR_METADATA_ID (10014)
// ============================================================================

TEST_CASE("should get SQL_ATTR_METADATA_ID default as SQL_FALSE", "[odbc-api][conn_attr][metadata_id][connecting]") {
  // Given A connected DBC handle (SQLGetConnectAttr on an unconnected handle is not reliably
  // forwarded to the driver by all Driver Managers before a driver is loaded)
  Connection conn;

  // When SQL_ATTR_METADATA_ID is queried without being set
  SQLULEN metadata_id = 99;
  SQLRETURN ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_METADATA_ID, &metadata_id, 0, nullptr);

  // Then It should return SQL_FALSE (0) by default
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(metadata_id == SQL_FALSE);
}

TEST_CASE("should set and get SQL_ATTR_METADATA_ID on a live connection",
          "[odbc-api][conn_attr][metadata_id][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_METADATA_ID is set to each supported value
  const SQLULEN value = GENERATE(SQL_TRUE, SQL_FALSE);
  SQLRETURN ret =
      SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_METADATA_ID, reinterpret_cast<SQLPOINTER>(value), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // Then Getting the attribute should return the same value
  SQLULEN metadata_id = 99;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_METADATA_ID, &metadata_id, 0, nullptr);
  REQUIRE(ret == SQL_SUCCESS);
  CHECK(metadata_id == value);
}

// ============================================================================
// SQL_ATTR_LOGIN_TIMEOUT (103) — pre-connect only (SNOW-3235558)
// ============================================================================

TEST_CASE("should set and get SQL_ATTR_LOGIN_TIMEOUT before connect", "[odbc-api][conn_attr][login_timeout]") {
  // Given An allocated but unconnected DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  // When SQL_ATTR_LOGIN_TIMEOUT is set before connecting
  ret = SQLSetConnectAttr(dbc.getHandle(), SQL_ATTR_LOGIN_TIMEOUT, reinterpret_cast<SQLPOINTER>(42), 0);
  REQUIRE(ret == SQL_SUCCESS);

  // Then it round-trips on GET when the DM forwards the value to the driver.
  // Some Driver Managers manage login timeout internally and may not return the
  // driver's value, so only assert the value when the read succeeds.
  SQLULEN timeout = 0;
  ret = SQLGetConnectAttr(dbc.getHandle(), SQL_ATTR_LOGIN_TIMEOUT, &timeout, 0, nullptr);
  if (SQL_SUCCEEDED(ret)) {
    NON_IODBC { CHECK(timeout == 42); }
  }
}

TEST_CASE("should reject SQL_ATTR_LOGIN_TIMEOUT set after connect with HY011",
          "[odbc-api][conn_attr][login_timeout][error][connecting]") {
  // Given A connected DBC handle
  Connection conn;

  // When SQL_ATTR_LOGIN_TIMEOUT (settable only before connect) is set post-connect
  SQLRETURN ret =
      SQLSetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_LOGIN_TIMEOUT, reinterpret_cast<SQLPOINTER>(30), 0);

  OLD_DRIVER_ONLY("BD#94") {
    // Old driver silently accepts and returns SQL_SUCCESS.
    CHECK(SQL_SUCCEEDED(ret));
  }
  NEW_DRIVER_ONLY("BD#94") {
    // New driver returns HY011 where the DM forwards the call; a DM that manages
    // login timeout itself (e.g. Windows DM) may intercept and return SQL_SUCCESS.
    if (!SQL_SUCCEEDED(ret)) {
      auto records = get_diag_rec(SQL_HANDLE_DBC, conn.handleWrapper().getHandle());
      REQUIRE(!records.empty());
      CHECK(records[0].sqlState == "HY011");
    }
  }
}

// ============================================================================
// SQL_ATTR_CURRENT_CATALOG (109) — string truncation (SNOW-3235558)
// ============================================================================

TEST_CASE("should truncate SQL_ATTR_CURRENT_CATALOG into a small buffer with 01004",
          "[odbc-api][conn_attr][current_catalog][connecting]") {
  // Given A connected DBC handle whose current catalog is a non-empty string
  Connection conn;
  char full[256] = {};
  SQLINTEGER full_len = 0;
  SQLRETURN ret =
      SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, full, sizeof(full), &full_len);
  REQUIRE(SQL_SUCCEEDED(ret));
  REQUIRE(full_len > 1);

  // When the catalog is fetched into a buffer too small to hold it
  char small[2] = {'\xFF', '\xFF'};
  SQLINTEGER out_len = -1;
  ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), SQL_ATTR_CURRENT_CATALOG, small, sizeof(small), &out_len);

  // Then It should signal truncation (SQL_SUCCESS_WITH_INFO / 01004) and
  // null-terminate the buffer. The exact StringLengthPtr value is
  // driver-manager-dependent — iODBC reports the truncated byte count (1)
  // while the Windows DM reports the full length in wide bytes (32) — so we
  // assert only that a positive length was written, not its precise value.
  CHECK(ret == SQL_SUCCESS_WITH_INFO);
  auto records = get_diag_rec(SQL_HANDLE_DBC, conn.handleWrapper().getHandle());
  REQUIRE(!records.empty());
  CHECK(records[0].sqlState == "01004");
  CHECK(small[1] == '\0');
  CHECK(out_len > 0);
}

// ============================================================================
// SQL_SF_CONN_ATTR_APPLICATION — custom Snowflake attribute, pre-connect (SNOW-3235558)
// ============================================================================

TEST_CASE("should set and get custom SQL_SF_CONN_ATTR_APPLICATION before connect",
          "[odbc-api][conn_attr][application]") {
  // Given An allocated but unconnected DBC handle
  EnvironmentHandleWrapper env;
  SQLRETURN ret = SQLSetEnvAttr(env.getHandle(), SQL_ATTR_ODBC_VERSION, reinterpret_cast<SQLPOINTER>(SQL_OV_ODBC3), 0);
  REQUIRE(ret == SQL_SUCCESS);
  ConnectionHandleWrapper dbc = env.createConnectionHandle();

  NEW_DRIVER_ONLY("BD#97") {
    // When the Snowflake-custom Application attribute is set before connecting
    char application[] = "my-odbc-app";
    ret = SQLSetConnectAttr(dbc.getHandle(), SQL_SF_CONN_ATTR_APPLICATION, reinterpret_cast<SQLPOINTER>(application),
                            SQL_NTS);
    REQUIRE(ret == SQL_SUCCESS);

    // Then it round-trips on GET.
    char result[64] = {};
    SQLINTEGER result_len = 0;
    ret = SQLGetConnectAttr(dbc.getHandle(), SQL_SF_CONN_ATTR_APPLICATION, result, sizeof(result), &result_len);
    NON_IODBC {
      REQUIRE(ret == SQL_SUCCESS);
      CHECK(std::string(result) == "my-odbc-app");
    }
    // iODBC's DM does not route a get of a driver-defined connection attribute
    // on an unconnected handle (it returns SQL_ERROR); the successful set above
    // is what we assert on that path.
  }
}

// ============================================================================
// Unknown connection attribute (SNOW-3235558)
// ============================================================================

TEST_CASE("should return HY092 when getting an unknown connection attribute",
          "[odbc-api][conn_attr][error][connecting]") {
  SKIP_OLD_DRIVER("BD#95", "New driver classifies out-of-range attribute identifiers as HY092");
  // Given A connected DBC handle
  Connection conn;

  // When an attribute identifier outside the ODBC-defined range is queried
  SQLULEN value = 0;
  SQLRETURN ret = SQLGetConnectAttr(conn.handleWrapper().getHandle(), 99999, &value, 0, nullptr);

  // Then It should return SQL_ERROR with SQLSTATE HY092.
  // Unlike SQL_ATTR_LOGIN_TIMEOUT (a known attribute intercepted by some DMs), attribute
  // 99999 is completely out of range and no DM returns SQL_SUCCESS for it — the error
  // path is unconditional.
  REQUIRE(!SQL_SUCCEEDED(ret));
  auto records = get_diag_rec(SQL_HANDLE_DBC, conn.handleWrapper().getHandle());
  REQUIRE(!records.empty());
  CHECK(records[0].sqlState == "HY092");
}
