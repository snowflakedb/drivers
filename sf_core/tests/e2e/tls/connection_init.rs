use crate::common::snowflake_test_client::SnowflakeTestClient;
use sf_core::config::param_names;

#[test]
fn should_initialize_connection_with_tls_options() {
    // Given Connection parameters are set
    let client = SnowflakeTestClient::with_default_jwt_auth_params();

    // And TLS certificate and hostname verification are enabled
    client.set_connection_option(param_names::VERIFY_HOSTNAME, "true");
    client.set_connection_option(param_names::VERIFY_CERTIFICATES, "true");

    // When Connection is initialized
    let result = client.connect();

    // Then Login should succeed
    client.verify_simple_query(result);
}
