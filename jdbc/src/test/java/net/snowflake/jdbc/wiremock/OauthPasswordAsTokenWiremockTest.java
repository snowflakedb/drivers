package net.snowflake.jdbc.wiremock;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.sql.Connection;
import java.sql.DriverManager;
import java.util.List;
import java.util.Properties;
import net.snowflake.client.api.datasource.SnowflakeDataSource;
import net.snowflake.client.api.datasource.SnowflakeDataSourceFactory;
import net.snowflake.client.api.driver.SnowflakeDriver;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

class OauthPasswordAsTokenWiremockTest extends BaseWiremockTest {

  private static final String LOGIN_PATH = "/session/v1/login-request";
  private static final ObjectMapper MAPPER = new ObjectMapper();

  @Test
  @Timeout(60)
  void shouldSendPasswordAsOauthTokenWhenTokenIsMissing() throws Exception {
    Properties props = oauthProperties();
    props.setProperty("password", "pool-refreshed-token");

    JsonNode data = loginRequestDataAfterConnecting(props);

    assertEquals("OAUTH", data.path("AUTHENTICATOR").asText());
    assertEquals("pool-refreshed-token", data.path("TOKEN").asText());
    assertFalse(data.has("PASSWORD"), "the password must be sent only as the token");
  }

  @Test
  @Timeout(60)
  void shouldPreferExplicitTokenOverPassword() throws Exception {
    Properties props = oauthProperties();
    props.setProperty("password", "pool-refreshed-token");
    props.setProperty("token", "explicit-token");

    JsonNode data = loginRequestDataAfterConnecting(props);

    assertEquals("explicit-token", data.path("TOKEN").asText());
    assertFalse(data.has("PASSWORD"));
  }

  @Test
  @Timeout(60)
  void shouldSendDataSourcePasswordAsOauthTokenWhenTokenIsMissing() throws Exception {
    registerLoginAndLogoutMappings();
    SnowflakeDataSource dataSource = SnowflakeDataSourceFactory.createDataSource();
    dataSource.setUrl(wiremockJdbcUrl() + "?ssl=off");
    dataSource.setAccount("test_account");
    dataSource.setAuthenticator("OAUTH");

    try (Connection connection = dataSource.getConnection("test_user", "pool-refreshed-token")) {
      assertFalse(connection.isClosed());
    }

    JsonNode data = singleLoginRequestData();
    assertEquals("OAUTH", data.path("AUTHENTICATOR").asText());
    assertEquals("pool-refreshed-token", data.path("TOKEN").asText());
    assertFalse(data.has("PASSWORD"), "the password must be sent only as the token");
  }

  private Properties oauthProperties() {
    Properties props = new Properties();
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    props.setProperty("authenticator", "OAUTH");
    return props;
  }

  private void registerLoginAndLogoutMappings() {
    wiremock.addMapping("auth/login_success_with_autocommit.json");
    wiremock.addMapping("session/logout_success.json");
  }

  private JsonNode loginRequestDataAfterConnecting(Properties props) throws Exception {
    registerLoginAndLogoutMappings();
    Class.forName(SnowflakeDriver.class.getName());
    try (Connection connection =
        DriverManager.getConnection(wiremockJdbcUrl() + "?ssl=off", props)) {
      assertFalse(connection.isClosed());
    }
    return singleLoginRequestData();
  }

  private JsonNode singleLoginRequestData() throws Exception {
    List<JsonNode> logins = wiremock.getRequests(LOGIN_PATH);
    assertEquals(1, logins.size());
    return MAPPER.readTree(WiremockClient.requestBody(logins.get(0))).path("data");
  }
}
