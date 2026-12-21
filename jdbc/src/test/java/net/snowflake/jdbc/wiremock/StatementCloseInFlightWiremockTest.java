package net.snowflake.jdbc.wiremock;

import static net.snowflake.jdbc.utils.JsonTestUtils.objectNode;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.node.ObjectNode;
import java.sql.Connection;
import java.sql.DriverManager;
import java.sql.SQLException;
import java.sql.Statement;
import java.time.Duration;
import java.util.Properties;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import net.snowflake.client.api.driver.SnowflakeDriver;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

class StatementCloseInFlightWiremockTest extends BaseWiremockTest {
  private static final String SQL = "SELECT 1";
  private static final String SUBMIT = "/queries/v1/query-request";
  private static final int STATEMENT_CLOSED_ERROR_CODE = 200024;
  private static final Duration RESPONSE_DELAY = Duration.ofSeconds(6);
  private static final Duration CLOSE_AFTER = Duration.ofMillis(1500);
  private static final Duration MIN_IN_FLIGHT = Duration.ofSeconds(4);

  @Test
  @Timeout(60)
  void shouldFailExecuteQueryWhenStatementIsClosedFromAnotherThreadWhileItIsInFlight()
      throws Exception {
    wiremock.addMapping("auth/login_success_with_autocommit.json");
    wiremock.addMapping("session/logout_success.json");
    wiremock.addMappingJson(delayedSelectMapping());
    ExecutorService closer = Executors.newSingleThreadExecutor();
    try (Connection connection = connect();
        Statement statement = connection.createStatement()) {
      Future<?> close =
          closer.submit(
              () -> {
                // WireMock journals a delayed request only after answering it, so the driver's
                // submission cannot be polled for. The response delay is far longer than this wait.
                Thread.sleep(CLOSE_AFTER.toMillis());
                statement.close();
                return null;
              });

      long startNanos = System.nanoTime();
      SQLException error =
          assertThrows(SQLException.class, () -> statement.executeQuery(SQL).close());
      Duration elapsed = Duration.ofNanos(System.nanoTime() - startNanos);

      close.get(10, TimeUnit.SECONDS);
      assertTrue(
          elapsed.compareTo(MIN_IN_FLIGHT) >= 0,
          "executeQuery failed after "
              + elapsed
              + ", so close() ran before the query was in flight");
      assertEquals(STATEMENT_CLOSED_ERROR_CODE, error.getErrorCode());
      assertTrue(statement.isClosed());
    } finally {
      closer.shutdownNow();
    }
  }

  private static String delayedSelectMapping() {
    ObjectNode mapping = objectNode();
    mapping.putObject("request").put("method", "POST").put("urlPath", SUBMIT);
    ObjectNode response =
        mapping
            .putObject("response")
            .put("status", 200)
            .put("fixedDelayMilliseconds", RESPONSE_DELAY.toMillis());
    response.putObject("headers").put("Content-Type", "application/json");
    ObjectNode body = response.putObject("jsonBody").put("success", true);
    body.putNull("code");
    body.putNull("message");
    ObjectNode data = body.putObject("data");
    data.put("queryId", "close-in-flight-query").put("statementTypeId", 4096);
    data.put("queryResultFormat", "json");
    data.putArray("rowtype")
        .addObject()
        .put("name", "1")
        .put("type", "fixed")
        .put("nullable", false)
        .put("precision", 1)
        .put("scale", 0)
        .putNull("length")
        .putNull("byteLength");
    data.putArray("rowset").addArray().add("1");
    data.put("total", 1).put("returned", 1);
    data.putArray("parameters");
    return mapping.toString();
  }

  private Connection connect() throws Exception {
    Properties props = new Properties();
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    props.setProperty("password", "test_password");
    props.setProperty("ssl", "off");
    Class.forName(SnowflakeDriver.class.getName());
    return DriverManager.getConnection(wiremockJdbcUrl(), props);
  }
}
