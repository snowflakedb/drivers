package net.snowflake.jdbc.wiremock;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;

import java.net.URI;
import java.sql.Connection;
import java.sql.DriverManager;
import java.util.Properties;
import net.snowflake.client.api.driver.SnowflakeDriver;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

class DatabaseMetaDataUrlWiremockTest extends BaseWiremockTest {

  @Test
  @Timeout(60)
  void shouldReturnServerUrlWithPortAndTrailingSlashWithoutQueryFromGetUrl() throws Exception {
    wiremock.addMapping("auth/login_success_with_autocommit.json");
    wiremock.addMapping("session/logout_success.json");
    URI wiremockUri = URI.create(wiremock.httpUrl());
    String expected =
        "jdbc:snowflake://" + wiremockUri.getHost() + ":" + wiremockUri.getPort() + "/";
    Properties props = new Properties();
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    Class.forName(SnowflakeDriver.class.getName());

    try (Connection connection =
        DriverManager.getConnection(
            wiremockJdbcUrl() + "?ssl=off&password=url-secret&warehouse=WH", props)) {
      String metadataUrl = connection.getMetaData().getURL();

      assertFalse(metadataUrl.contains("url-secret"), "getURL leaked the password: " + metadataUrl);
      assertEquals(expected, metadataUrl);
    }
  }
}
