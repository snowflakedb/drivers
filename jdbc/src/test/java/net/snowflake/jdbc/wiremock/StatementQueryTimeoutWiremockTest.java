package net.snowflake.jdbc.wiremock;

import static net.snowflake.jdbc.utils.JsonTestUtils.objectNode;
import static net.snowflake.jdbc.utils.JsonTestUtils.parseJson;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertThrowsExactly;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import java.net.URI;
import java.sql.Connection;
import java.sql.DriverManager;
import java.sql.PreparedStatement;
import java.sql.SQLException;
import java.sql.Statement;
import java.time.Duration;
import java.util.Arrays;
import java.util.List;
import java.util.Properties;
import net.snowflake.client.api.driver.SnowflakeDriver;
import net.snowflake.client.api.exception.SnowflakeSQLException;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

class StatementQueryTimeoutWiremockTest extends BaseWiremockTest {
  private static final String SQL = "SELECT 1";
  private static final String SUBMIT = "/queries/v1/query-request";
  private static final String RESULT = "/queries/mock-timeout-query/result";
  private static final String ABORT = "/queries/v1/abort-request";
  private static final String SERVER_TIMEOUT_MESSAGE =
      "Statement reached its statement or warehouse timeout of 2 second(s) and was canceled.";

  @ParameterizedTest(name = "prepared={0}")
  @ValueSource(booleans = {false, true})
  void shouldForwardQueryTimeoutAndPreserveTheServerError(boolean prepared) throws Exception {
    stubServerTimeout();

    try (Connection connection = connect();
        Statement statement =
            prepared ? connection.prepareStatement(SQL) : connection.createStatement()) {
      statement.setQueryTimeout(2);

      SQLException error =
          assertThrows(
              SQLException.class,
              () -> {
                if (prepared) {
                  ((PreparedStatement) statement).execute();
                } else {
                  statement.execute(SQL);
                }
              });

      assertServerTimeout(error);
    }
    wiremock.verifyRequestCount(1, SUBMIT);
  }

  @Test
  void shouldForwardQueryTimeoutOnExecuteUpdate() throws Exception {
    stubServerTimeout();

    try (Connection connection = connect();
        Statement statement = connection.createStatement()) {
      statement.setQueryTimeout(2);
      SQLException error =
          assertThrows(
              SQLException.class, () -> statement.executeUpdate("INSERT INTO t VALUES (1)"));
      assertServerTimeout(error);
    }
    wiremock.verifyRequestCount(1, SUBMIT);
  }

  @Test
  void shouldOmitStatementTimeoutByDefault() throws Exception {
    wiremock.addMapping("query/show_objects_empty.json");

    try (Connection connection = connect();
        Statement statement = connection.createStatement()) {
      statement.execute("SHOW OBJECTS");
    }

    List<JsonNode> submissions = wiremock.getRequests(SUBMIT);
    assertEquals(1, submissions.size());
    JsonNode request = parseJson(submissions.get(0).path("body").asText());
    assertFalse(request.path("parameters").has("STATEMENT_TIMEOUT_IN_SECONDS"));
  }

  @Test
  @Timeout(30)
  void shouldAbortAnAcceptedQueryWhenTheShorterConnectionTimeoutExpiresDuringAPollOutage()
      throws Exception {
    ObjectNode accepted = objectNode().put("success", true).put("code", "333334");
    accepted.putObject("data").put("queryId", "mock-timeout-query").put("getResultUrl", RESULT);
    stubSubmission(1, accepted);
    wiremock.addMappingJson(
        "{\"request\":{\"method\":\"GET\",\"urlPath\":\""
            + RESULT
            + "\"},\"response\":{\"status\":503,\"headers\":{\"Retry-After\":\"120\"}}}");
    wiremock.addMappingJson(
        "{\"request\":{\"method\":\"POST\",\"urlPath\":\""
            + ABORT
            + "\"},\"response\":{\"status\":200,\"jsonBody\":{\"success\":true}}}");

    Properties properties = new Properties();
    properties.setProperty("queryTimeout", "3");
    try (Connection connection = connect(properties);
        Statement statement = connection.createStatement()) {
      statement.setQueryTimeout(1);
      SQLException error =
          assertThrowsExactly(SnowflakeSQLException.class, () -> statement.execute(SQL));
      // BD#statement-query-timeout: the client deadline has its own error codes.
      assertEquals(0, error.getErrorCode());
      assertEquals("HYT00", error.getSQLState());
      assertEquals("Query timed out after 3s", error.getMessage());

      wiremock.verifyRequestCount(1, RESULT);
      List<JsonNode> submissions = wiremock.getRequests(SUBMIT);
      assertEquals(1, submissions.size());
      String requestId =
          Arrays.stream(URI.create(submissions.get(0).path("url").asText()).getQuery().split("&"))
              .filter(parameter -> parameter.startsWith("requestId="))
              .map(parameter -> parameter.substring("requestId=".length()))
              .findFirst()
              .orElseThrow(() -> new AssertionError("Missing submission request ID"));
      JsonNode abort = parseJson(awaitAbort().path("body").asText());
      assertEquals(requestId, abort.path("requestId").asText());
      assertEquals(SQL, abort.path("sqlText").asText());
    }
  }

  private void stubServerTimeout() {
    ObjectNode failure =
        objectNode()
            .put("success", false)
            .put("code", "000630")
            .put("message", SERVER_TIMEOUT_MESSAGE);
    failure.putObject("data").put("queryId", "mock-timeout-query").put("sqlState", "57014");
    stubSubmission(2, failure);
  }

  private static void assertServerTimeout(SQLException error) {
    // BD#statement-query-timeout: Snowflake reports its statement timeout error.
    assertEquals(630, error.getErrorCode());
    assertEquals("57014", error.getSQLState());
    assertEquals(SERVER_TIMEOUT_MESSAGE, error.getMessage());
  }

  private JsonNode awaitAbort() throws InterruptedException {
    long deadline = System.nanoTime() + Duration.ofSeconds(5).toNanos();
    List<JsonNode> requests = wiremock.getRequests(ABORT);
    while (requests.isEmpty() && System.nanoTime() < deadline) {
      Thread.sleep(50);
      requests = wiremock.getRequests(ABORT);
    }
    assertEquals(1, requests.size(), "the expired statement should send one abort");
    return requests.get(0);
  }

  private void stubSubmission(int seconds, JsonNode body) {
    ObjectNode mapping = objectNode();
    ObjectNode request = mapping.putObject("request").put("method", "POST").put("urlPath", SUBMIT);
    request
        .putArray("bodyPatterns")
        .addObject()
        .putObject("matchesJsonPath")
        .put("expression", "$.parameters.STATEMENT_TIMEOUT_IN_SECONDS")
        .put("equalTo", Integer.toString(seconds));
    mapping.putObject("response").put("status", 200).set("jsonBody", body);
    wiremock.addMappingJson(mapping.toString());
  }

  private Connection connect() throws Exception {
    return connect(new Properties());
  }

  private Connection connect(Properties props) throws Exception {
    wiremock.addMapping("auth/login_success_any.json");
    wiremock.addMapping("session/logout_success.json");
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    props.setProperty("password", "test_password");
    props.setProperty("protocol", "http");
    props.setProperty("retry_max_attempts", "1");
    Class.forName(SnowflakeDriver.class.getName());
    return DriverManager.getConnection(wiremockJdbcUrl(), props);
  }
}
