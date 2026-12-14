package net.snowflake.jdbc.utils;

import static net.snowflake.jdbc.utils.TestParameters.loadDefaultConnectionProperties;
import static net.snowflake.jdbc.utils.TestParameters.withDefaultAuth;

import java.sql.Connection;
import java.sql.DriverManager;
import java.sql.SQLException;
import java.sql.Statement;
import java.util.Properties;
import java.util.UUID;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.snowflake.client.api.driver.SnowflakeDriver;

/**
 * Gives each test JVM its own schema, so what a cancelled or killed run leaves behind lands in a
 * schema that the nightly environment cleanup drops, instead of in the schema every run shares.
 *
 * <p>The schema is created on first use, so a JVM that never opens an integration connection never
 * connects here. {@link TestSchemaSessionListener} drops it when the JVM's test session closes.
 *
 * <p>Isolation never fails a run. When the schema cannot be created, or {@value #SHARED_SCHEMA_ENV}
 * is {@code true}, {@link #name()} returns the configured {@code SNOWFLAKE_TEST_SCHEMA}.
 */
public final class TestSchema {

  /** Set to {@code true} to use the configured schema instead of a schema per test JVM. */
  static final String SHARED_SCHEMA_ENV = "JDBC_TEST_SHARED_SCHEMA";

  /** Contains no underscore, which metadata calls would treat as a wildcard in a schema name. */
  private static final String NAME_PREFIX = "JDBCTEST";

  private static final Logger LOGGER = Logger.getLogger(TestSchema.class.getName());

  private static String name;
  private static boolean created;

  private TestSchema() {}

  /** The schema integration tests in this JVM run in, created on the first call. */
  public static synchronized String name() {
    if (name == null) {
      name = createOrFallBack();
    }
    return name;
  }

  /** Drops the schema if {@link #name()} created one. Called once when the test session ends. */
  static synchronized void dropIfCreated() {
    if (!created) {
      return;
    }
    try (Connection connection = openAdminConnection();
        Statement statement = connection.createStatement()) {
      statement.execute("DROP SCHEMA IF EXISTS " + name + " CASCADE");
    } catch (SQLException | RuntimeException e) {
      LOGGER.log(
          Level.WARNING,
          "Could not drop test schema " + name + ", the nightly environment cleanup will",
          e);
    } finally {
      created = false;
    }
  }

  static String newSchemaName() {
    return NAME_PREFIX + UUID.randomUUID().toString().replace("-", "").toUpperCase();
  }

  private static String createOrFallBack() {
    String configured = TestParameters.get("SNOWFLAKE_TEST_SCHEMA");
    if (Boolean.parseBoolean(System.getenv(SHARED_SCHEMA_ENV))) {
      return configured;
    }
    String schema = newSchemaName();
    try (Connection connection = openAdminConnection();
        Statement statement = connection.createStatement()) {
      statement.execute("CREATE SCHEMA " + schema);
      created = true;
      return schema;
    } catch (SQLException | RuntimeException e) {
      LOGGER.log(
          Level.WARNING,
          "Could not create a test schema, using "
              + configured
              + " and leaving cleanup to the nightly environment cleanup",
          e);
      return configured;
    }
  }

  /** Connects in the configured schema, which exists, because the test schema does not yet. */
  private static Connection openAdminConnection() throws SQLException {
    Properties props = withDefaultAuth(loadDefaultConnectionProperties());
    try {
      Class.forName(SnowflakeDriver.class.getName());
    } catch (ClassNotFoundException e) {
      throw new SQLException(e);
    }
    return DriverManager.getConnection(TestParameters.buildJdbcUrl(props), props);
  }
}
