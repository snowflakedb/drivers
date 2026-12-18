#include <sql.h>
#include <sqlext.h>
#include <sqltypes.h>

#include <sstream>
#include <string>

#include <catch2/catch_test_macros.hpp>
#include <catch2/matchers/catch_matchers_all.hpp>

#include "compatibility.hpp"
#include "get_diag_rec.hpp"
#include "require.hpp"
#include "test_setup.hpp"

TEST_CASE("should log in with the password when AUTHENTICATOR is unset and a private key is also set",
          "[e2e][authentication][default_authenticator][requires_no_mfa]") {
  REQUIRE_NO_MFA("requires parameters_aws_local.json");

  // Given AUTHENTICATOR is unset, a valid private key file is provided and PWD is wrong
  auto params = get_test_parameters("testconnection");
  std::stringstream ss;
  read_default_params(ss, params);
  ss << "PRIV_KEY_FILE=" << get_or_create_private_key_file(params) << ";";
  add_param_optional<std::string>(ss, params, "SNOWFLAKE_TEST_PRIVATE_KEY_PASSWORD", "PRIV_KEY_FILE_PWD");
  ss << "PWD=definitely_not_a_valid_password_12345;";

  // When Trying to Connect
  auto records = require_connection_failed(ss.str());

  // Then Password login is rejected instead of key-pair login succeeding
  REQUIRE(records.size() == 1);
  CHECK(records[0].sqlState == "28000");
  CHECK_THAT(records[0].messageText, Catch::Matchers::ContainsSubstring("Incorrect username or password"));
}
