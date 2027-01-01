#include <sql.h>
#include <sqlext.h>

#include <algorithm>
#include <atomic>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>

#include <catch2/catch_test_macros.hpp>
#include <catch2/matchers/catch_matchers_all.hpp>

#include "Connection.hpp"
#include "EnvOverride.hpp"
#include "HandleWrapper.hpp"
#include "WiremockClient.hpp"
#include "compatibility.hpp"
#include "external_browser_test_helpers.hpp"
#include "get_diag_rec.hpp"
#include "odbc_cast.hpp"
#include "odbc_matchers.hpp"
#include "platform.hpp"
#include "test_setup.hpp"

using external_browser_test::BrowserCallbackResult;
using external_browser_test::callback_error_text;
using external_browser_test::run_browser_callback;

// =============================================================================
// Helpers
// =============================================================================

static std::string eb_conn_str_with_caching(const WiremockClient& wm) {
  std::ostringstream ss;
  configure_driver_string(ss);
  ss << "SERVER=localhost;";
  ss << "PORT=" << wm.port() << ";";
  ss << "ACCOUNT=testaccount;";
  ss << "UID=eb_lock_user;";
  ss << "AUTHENTICATOR=EXTERNALBROWSER;";
  ss << "CLIENT_STORE_TEMPORARY_CREDENTIAL=true;";
  ss << "SSL=off;";
  return ss.str();
}

static std::string eb_conn_str_with_locking_disabled(const WiremockClient& wm) {
  std::ostringstream ss;
  configure_driver_string(ss);
  ss << "SERVER=localhost;";
  ss << "PORT=" << wm.port() << ";";
  ss << "ACCOUNT=testaccount;";
  ss << "UID=eb_nolock_user;";
  ss << "AUTHENTICATOR=EXTERNALBROWSER;";
  ss << "CLIENT_STORE_TEMPORARY_CREDENTIAL=true;";
  ss << "DISABLE_PARALLEL_USER_PROMPT=false;";
  ss << "SSL=off;";
  return ss.str();
}

static std::string eb_conn_str_no_caching(const WiremockClient& wm) {
  std::ostringstream ss;
  configure_driver_string(ss);
  ss << "SERVER=localhost;";
  ss << "PORT=" << wm.port() << ";";
  ss << "ACCOUNT=testaccount;";
  ss << "UID=eb_nocache_user;";
  ss << "AUTHENTICATOR=EXTERNALBROWSER;";
  ss << "CLIENT_STORE_TEMPORARY_CREDENTIAL=false;";
  ss << "SSL=off;";
  return ss.str();
}

// =============================================================================
// Scenario: should show only one external browser prompt when multiple
//           connections authenticate concurrently
// =============================================================================

TEST_CASE("should show only one external browser prompt when multiple connections authenticate concurrently",
          "[integration][authentication][parallel_user_prompt_locking]") {
#ifdef _WIN32
  SKIP("WireMock tests not yet validated on Windows");
#endif
  SKIP_OLD_DRIVER("", "New-driver-only: prompt-lock serialization");
  EnvOverride browser_env("SF_TEST_BROWSER_OPENER", "noop");

  // Given clientStoreTemporaryCredential is enabled and DISABLE_PARALLEL_USER_PROMPT is true
  WiremockClient wm;
  // And Wiremock returns valid ssoUrl and proofKey for authenticator-request
  wm.add_mapping_file("auth/external_browser_authenticator_request.json");

  // First connection gets idToken in its response; after the lock is released the second
  // connection finds the cached idToken and logs in with AUTHENTICATOR=ID_TOKEN.
  // And Login endpoint returns success
  wm.add_mapping_file("auth/login_success_external_browser_with_id_token.json");
  wm.add_mapping_file("auth/login_success_cached_id_token.json");

  // When Multiple connections attempt external browser login concurrently
  auto conn_str = eb_conn_str_with_caching(wm);
  SQLRETURN ret1{SQL_SUCCESS}, ret2{SQL_SUCCESS};

  auto env1 = Connection::initEnv();
  ConnectionHandleWrapper dbc1 = env1.createConnectionHandle();
  auto env2 = Connection::initEnv();
  ConnectionHandleWrapper dbc2 = env2.createConnectionHandle();

  // Deliver the callback once the first authenticator-request appears (the
  // second connection will block on the prompt-lock and then reuse the cache).
  // The callback poll ends when both connections have returned.
  std::atomic<bool> connects_done{false};
  BrowserCallbackResult callback;
  std::thread callback_thread([&]() { run_browser_callback(wm, "browser_sso_token_locked", connects_done, callback); });

  std::thread conn2_thread([&]() {
    ret2 = SQLDriverConnect(dbc2.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                            SQL_DRIVER_NOPROMPT);
  });
  ret1 = SQLDriverConnect(dbc1.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                          SQL_DRIVER_NOPROMPT);
  conn2_thread.join();
  connects_done = true;
  callback_thread.join();

  // Then Only one authenticator-request is sent to the server
  auto authn_reqs = wm.find_requests("/session/authenticator-request.*");
  INFO("browser callback: " << callback_error_text(callback));
  REQUIRE(authn_reqs.size() == 1);

  // And All connections succeed
  REQUIRE_ODBC(ret1, dbc1);
  REQUIRE_ODBC(ret2, dbc2);
  REQUIRE(callback.delivered);

  SQLRETURN rdis1 = SQLDisconnect(dbc1.getHandle());
  REQUIRE_ODBC(rdis1, dbc1);
  SQLRETURN rdis2 = SQLDisconnect(dbc2.getHandle());
  REQUIRE_ODBC(rdis2, dbc2);
}

// =============================================================================
// Scenario: should show only one MFA prompt when multiple connections
//           authenticate concurrently
// =============================================================================

TEST_CASE("should show only one MFA prompt when multiple connections authenticate concurrently",
          "[integration][authentication][parallel_user_prompt_locking]") {
#ifdef _WIN32
  SKIP("WireMock tests not yet validated on Windows");
#endif
  SKIP_OLD_DRIVER("", "New-driver-only: prompt-lock serialization");

  // Given clientStoreTemporaryCredential is enabled and DISABLE_PARALLEL_USER_PROMPT is true
  WiremockClient wm;
  // And Wiremock returns successful login with MFA token for the first connection
  wm.add_mapping_file("auth/mfa_login_success_with_mfa_token.json");
  wm.add_mapping_file("auth/mfa_login_success_with_cached_token.json");

  std::ostringstream mfa_ss;
  configure_driver_string(mfa_ss);
  mfa_ss << "SERVER=localhost;PORT=" << wm.port() << ";ACCOUNT=testaccount;";
  mfa_ss << "UID=mfa_lock_user;PWD=test_password;";  // pragma: allowlist secret
  mfa_ss << "AUTHENTICATOR=USERNAME_PASSWORD_MFA;";
  mfa_ss << "CLIENT_STORE_TEMPORARY_CREDENTIAL=true;";
  mfa_ss << "SSL=off;";
  auto mfa_conn_str = mfa_ss.str();

  SQLRETURN ret1{SQL_SUCCESS}, ret2{SQL_SUCCESS};
  auto env1 = Connection::initEnv();
  ConnectionHandleWrapper dbc1 = env1.createConnectionHandle();
  auto env2 = Connection::initEnv();
  ConnectionHandleWrapper dbc2 = env2.createConnectionHandle();

  // When Multiple connections attempt username_password_mfa login concurrently
  std::thread conn2_thread([&]() {
    ret2 = SQLDriverConnect(dbc2.getHandle(), nullptr, sqlchar(mfa_conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                            SQL_DRIVER_NOPROMPT);
  });
  ret1 = SQLDriverConnect(dbc1.getHandle(), nullptr, sqlchar(mfa_conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                          SQL_DRIVER_NOPROMPT);
  conn2_thread.join();

  // Interactive MFA logins lack a TOKEN field; cached-token logins include TOKEN — exclude them.
  // Then Only one interactive MFA login-request is sent to the server
  auto all_login_reqs = wm.find_requests("/session/v1/login-request.*");
  int interactive_count = 0;
  for (const auto& r : all_login_reqs) {
    const auto& obj = r.get<picojson::object>();
    auto body_it = obj.find("body");
    if (body_it != obj.end() && body_it->second.is<std::string>()) {
      picojson::value jv;
      picojson::parse(jv, body_it->second.get<std::string>());
      auto& data = jv.get<picojson::object>()["data"].get<picojson::object>();
      auto auth_it = data.find("AUTHENTICATOR");
      auto token_it = data.find("TOKEN");
      bool is_mfa = auth_it != data.end() && auth_it->second.get<std::string>() == "USERNAME_PASSWORD_MFA";
      bool has_cached_token =
          token_it != data.end() && token_it->second.is<std::string>() && !token_it->second.get<std::string>().empty();
      if (is_mfa && !has_cached_token) ++interactive_count;
    }
  }
  REQUIRE(interactive_count == 1);

  // And All connections succeed using the cached MFA token
  REQUIRE_ODBC(ret1, dbc1);
  REQUIRE_ODBC(ret2, dbc2);

  SQLRETURN rdis1 = SQLDisconnect(dbc1.getHandle());
  REQUIRE_ODBC(rdis1, dbc1);
  SQLRETURN rdis2 = SQLDisconnect(dbc2.getHandle());
  REQUIRE_ODBC(rdis2, dbc2);
}

// =============================================================================
// Scenario: should show independent prompts when DISABLE_PARALLEL_USER_PROMPT
//           is false
// =============================================================================

TEST_CASE("should show independent prompts when DISABLE_PARALLEL_USER_PROMPT is false",
          "[integration][authentication][parallel_user_prompt_locking]") {
#ifdef _WIN32
  SKIP("WireMock tests not yet validated on Windows");
#endif
  SKIP_OLD_DRIVER("", "New-driver-only: prompt-lock serialization");
  EnvOverride browser_env("SF_TEST_BROWSER_OPENER", "noop");

  // Given clientStoreTemporaryCredential is enabled and DISABLE_PARALLEL_USER_PROMPT is false
  WiremockClient wm;
  // And Wiremock returns valid ssoUrl and proofKey for each authenticator-request
  wm.add_mapping_file("auth/external_browser_authenticator_request.json");
  wm.add_mapping_file("auth/external_browser_authenticator_request.json");

  // And Login endpoint returns success
  wm.add_mapping_file("auth/login_success_external_browser.json");
  wm.add_mapping_file("auth/login_success_external_browser.json");

  auto conn_str = eb_conn_str_with_locking_disabled(wm);
  SQLRETURN ret1{SQL_SUCCESS}, ret2{SQL_SUCCESS};
  auto env1 = Connection::initEnv();
  ConnectionHandleWrapper dbc1 = env1.createConnectionHandle();
  auto env2 = Connection::initEnv();
  ConnectionHandleWrapper dbc2 = env2.createConnectionHandle();

  // Each callback thread targets a specific authenticator-request by index to
  // avoid routing two callbacks to the same connection's loopback port.
  // Serialize WireMock admin API calls: find_requests is not thread-safe when
  // two callback threads share the same WiremockClient connection.

  // When Multiple connections attempt external browser login concurrently
  std::mutex wm_mutex;
  std::atomic<bool> connects_done{false};
  BrowserCallbackResult callback1;
  BrowserCallbackResult callback2;
  std::thread cb1_thread([&]() { run_browser_callback(wm, "nlock_token_1", connects_done, callback1, 0, &wm_mutex); });
  std::thread cb2_thread([&]() { run_browser_callback(wm, "nlock_token_2", connects_done, callback2, 1, &wm_mutex); });

  std::thread conn2_thread([&]() {
    ret2 = SQLDriverConnect(dbc2.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                            SQL_DRIVER_NOPROMPT);
  });
  ret1 = SQLDriverConnect(dbc1.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                          SQL_DRIVER_NOPROMPT);
  conn2_thread.join();
  connects_done = true;
  cb1_thread.join();
  cb2_thread.join();

  // Then Each connection sends its own authenticator-request to the server
  auto authn_reqs = wm.find_requests("/session/authenticator-request.*");
  INFO("browser callback 1: " << callback_error_text(callback1));
  INFO("browser callback 2: " << callback_error_text(callback2));
  REQUIRE(authn_reqs.size() >= 2);

  // And All connections succeed independently
  REQUIRE_ODBC(ret1, dbc1);
  REQUIRE_ODBC(ret2, dbc2);
  REQUIRE(callback1.delivered);
  REQUIRE(callback2.delivered);

  SQLRETURN rdis1 = SQLDisconnect(dbc1.getHandle());
  REQUIRE_ODBC(rdis1, dbc1);
  SQLRETURN rdis2 = SQLDisconnect(dbc2.getHandle());
  REQUIRE_ODBC(rdis2, dbc2);
}

// =============================================================================
// Scenario: should show independent prompts when clientStoreTemporaryCredential
//           is false
// =============================================================================

TEST_CASE("should show independent prompts when clientStoreTemporaryCredential is false",
          "[integration][authentication][parallel_user_prompt_locking]") {
#ifdef _WIN32
  SKIP("WireMock tests not yet validated on Windows");
#endif
  SKIP_OLD_DRIVER("", "New-driver-only: prompt-lock serialization");
  EnvOverride browser_env("SF_TEST_BROWSER_OPENER", "noop");

  // Given clientStoreTemporaryCredential is disabled and DISABLE_PARALLEL_USER_PROMPT is true
  WiremockClient wm;
  // And Wiremock returns valid ssoUrl and proofKey for each authenticator-request
  wm.add_mapping_file("auth/external_browser_authenticator_request.json");
  wm.add_mapping_file("auth/external_browser_authenticator_request.json");

  // And Login endpoint returns success
  wm.add_mapping_file("auth/login_success_external_browser.json");
  wm.add_mapping_file("auth/login_success_external_browser.json");

  auto conn_str = eb_conn_str_no_caching(wm);
  SQLRETURN ret1{SQL_SUCCESS}, ret2{SQL_SUCCESS};
  auto env1 = Connection::initEnv();
  ConnectionHandleWrapper dbc1 = env1.createConnectionHandle();
  auto env2 = Connection::initEnv();
  ConnectionHandleWrapper dbc2 = env2.createConnectionHandle();

  // Each callback thread targets a specific authenticator-request by index to
  // avoid routing two callbacks to the same connection's loopback port.
  // Serialize WireMock admin API calls: find_requests is not thread-safe when
  // two callback threads share the same WiremockClient connection.

  // When Multiple connections attempt external browser login concurrently
  std::mutex wm_mutex2;
  std::atomic<bool> connects_done{false};
  BrowserCallbackResult callback1;
  BrowserCallbackResult callback2;
  std::thread cb1_thread(
      [&]() { run_browser_callback(wm, "nocache_token_1", connects_done, callback1, 0, &wm_mutex2); });
  std::thread cb2_thread(
      [&]() { run_browser_callback(wm, "nocache_token_2", connects_done, callback2, 1, &wm_mutex2); });

  std::thread conn2_thread([&]() {
    ret2 = SQLDriverConnect(dbc2.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                            SQL_DRIVER_NOPROMPT);
  });
  ret1 = SQLDriverConnect(dbc1.getHandle(), nullptr, sqlchar(conn_str.c_str()), SQL_NTS, nullptr, 0, nullptr,
                          SQL_DRIVER_NOPROMPT);
  conn2_thread.join();
  connects_done = true;
  cb1_thread.join();
  cb2_thread.join();

  // Then Each connection sends its own authenticator-request to the server
  auto authn_reqs = wm.find_requests("/session/authenticator-request.*");
  INFO("browser callback 1: " << callback_error_text(callback1));
  INFO("browser callback 2: " << callback_error_text(callback2));
  REQUIRE(authn_reqs.size() >= 2);

  // And All connections succeed independently
  REQUIRE_ODBC(ret1, dbc1);
  REQUIRE_ODBC(ret2, dbc2);
  REQUIRE(callback1.delivered);
  REQUIRE(callback2.delivered);

  SQLRETURN rdis1 = SQLDisconnect(dbc1.getHandle());
  REQUIRE_ODBC(rdis1, dbc1);
  SQLRETURN rdis2 = SQLDisconnect(dbc2.getHandle());
  REQUIRE_ODBC(rdis2, dbc2);
}
