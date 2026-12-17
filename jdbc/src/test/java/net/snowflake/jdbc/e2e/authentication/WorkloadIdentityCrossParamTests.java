package net.snowflake.jdbc.e2e.authentication;

import static net.snowflake.jdbc.utils.TestParameters.loadDefaultConnectionProperties;
import static net.snowflake.jdbc.utils.TestParameters.withDefaultAuth;

import java.sql.Connection;
import java.util.Properties;
import net.snowflake.jdbc.utils.WithConnect;
import net.snowflake.jdbc.utils.WithQueryUtils;
import org.junit.jupiter.api.Test;

/** Workload-identity settings supplied under a non-WIF authenticator are ignored. */
class WorkloadIdentityCrossParamTests implements WithQueryUtils, WithConnect {

  @Test
  void shouldIgnoreWifParamUnderNonWifAuthenticator() throws Exception {
    // Given the default authenticator plus a WIF-only param
    Properties props = withDefaultAuth(loadDefaultConnectionProperties());
    props.setProperty("workload_identity_provider", "AWS");

    // When Trying to Connect
    try (Connection conn = connect(props)) {
      // Then the WIF param is ignored and a simple query can be executed
      assertSimpleQuerySucceeds(conn);
    }
  }

  @Test
  void shouldIgnoreMalformedWorkloadIdentityHostUnderNonWifAuthenticator() throws Exception {
    // Given the default authenticator plus a malformed workloadIdentityHost
    Properties props = withDefaultAuth(loadDefaultConnectionProperties());
    props.setProperty("workloadIdentityHost", "not a host://");

    // When Trying to Connect
    try (Connection conn = connect(props)) {
      // Then the host is ignored and a simple query can be executed
      assertSimpleQuerySucceeds(conn);
    }
  }
}
