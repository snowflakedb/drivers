#include <sql.h>
#include <sqlext.h>
#include <sqltypes.h>

#include <string>

#include <catch2/catch_test_macros.hpp>

#include "Connection.hpp"
#include "get_data.hpp"
#include "test_setup.hpp"

TEST_CASE("should ignore a WIF param under a non-WIF authenticator",
          "[e2e][authentication][workload_identity_cross_param]") {
  // Given the default connection string (AUTHENTICATOR=SNOWFLAKE_JWT) plus a WIF-only param.
  auto conn_str = get_connection_string() + "WORKLOAD_IDENTITY_PROVIDER=AWS;";

  // When Trying to Connect
  Connection conn(conn_str);

  // Then the WIF param is ignored and a simple query can be executed
  auto stmt = conn.execute_fetch("SELECT 1");
  CHECK(get_data<SQL_C_LONG>(stmt, 1) == 1);
}
