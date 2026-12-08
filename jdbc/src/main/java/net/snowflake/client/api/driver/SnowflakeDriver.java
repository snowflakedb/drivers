package net.snowflake.client.api.driver;

import java.sql.Connection;
import java.sql.Driver;
import java.sql.DriverManager;
import java.sql.DriverPropertyInfo;
import java.sql.SQLException;
import java.util.Properties;
import java.util.logging.Logger;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import net.snowflake.client.api.exception.SnowflakeSQLException;
import net.snowflake.client.internal.api.implementation.Decorators;
import net.snowflake.client.internal.api.implementation.connection.AutoConnectionUrl;
import net.snowflake.client.internal.api.implementation.connection.ConnectionString;
import net.snowflake.client.internal.api.implementation.connection.SnowflakeConnectionImpl;
import net.snowflake.client.internal.api.implementation.exception.AutoConnectionExceptionMapper;
import net.snowflake.client.internal.api.implementation.exception.SqlExceptionMapper;
import net.snowflake.client.internal.api.implementation.parameters.ConnectionOptionsResolver;
import net.snowflake.client.internal.log.SFLogger;
import net.snowflake.client.internal.log.SFLoggerFactory;
import net.snowflake.client.internal.unicore.NativeLibraryLoader;
import net.snowflake.client.internal.unicore.ProtobufApis;
import net.snowflake.client.internal.util.DriverPropertyInfoUtil;
import net.snowflake.client.internal.util.UnmodifiableProperties;

/**
 * Snowflake JDBC Driver implementation
 *
 * <p>This is a stub implementation that provides the basic JDBC Driver interface and delegates to
 * native Rust implementation via JNI.
 *
 * <p>The query parameters of a {@code jdbc:snowflake:auto} URL override the matching
 * connections.toml keys. Set {@code SNOWFLAKE_JDBC_RESTRICT_AUTO_URL_OVERRIDES=true} or the {@code
 * net.snowflake.jdbc.restrict_auto_url_overrides} system property to reject URL parameters that
 * select the destination, TLS, proxy, authentication source or local file paths.
 */
public class SnowflakeDriver implements Driver {
  private static final SFLogger logger = SFLoggerFactory.getLogger(SnowflakeDriver.class);
  private final ConnectionFactory connectionFactory;

  /** The driver instance registered with {@link DriverManager}. */
  public static final SnowflakeDriver INSTANCE;

  /**
   * Empty connection properties. Every mutating call throws {@link UnsupportedOperationException}.
   */
  public static final Properties EMPTY_PROPERTIES = new UnmodifiableProperties();

  public SnowflakeDriver() {
    this(SnowflakeConnectionImpl::new);
  }

  SnowflakeDriver(ConnectionFactory connectionFactory) {
    this.connectionFactory = connectionFactory;
  }

  // Up to 9 digits keeps the result within Integer.MAX_VALUE so parseInt cannot overflow.
  // Declared before the constants below because their initializers call parseVersionComponent.
  private static final Pattern LEADING_DIGITS = Pattern.compile("\\d{1,9}");

  public static final String DRIVER_NAME = "Snowflake JDBC Driver";

  public static final String JDBC_SPEC_VERSION = "4.2";

  /** Sourced from {@code build.gradle}'s {@code project.version} via the generated class. */
  public static final String DRIVER_VERSION = DriverVersion.VALUE;

  // Version reported to GS at login only, decoupled from the published artifact version: GS's
  // validateClientVersion rejects CLIENT_APP_ID="JDBC" below its floors (min 2.3.1, crypto floors
  // up to 2.5.0) as CLIENT_TOO_OLD.
  // sf_core sends this value as CLIENT_APP_VERSION and derives
  // CLIENT_ENVIRONMENT.RELEASE_TYPE from the suffix. A GA version has no suffix, so
  // RELEASE_TYPE is omitted.
  public static final String CLIENT_APP_VERSION = "5.0.0";

  public static final int MAJOR_VERSION = parseVersionComponent(DRIVER_VERSION, 0);
  public static final int MINOR_VERSION = parseVersionComponent(DRIVER_VERSION, 1);

  public static final int JDBC_SPEC_MAJOR = parseVersionComponent(JDBC_SPEC_VERSION, 0);
  public static final int JDBC_SPEC_MINOR = parseVersionComponent(JDBC_SPEC_VERSION, 1);

  public static String getDriverVersion() {
    return DRIVER_VERSION;
  }

  /** Returns the driver version, the same value as {@link #getDriverVersion()}. */
  public static String getImplementationVersion() {
    return DRIVER_VERSION;
  }

  /** Returns the patch component of the driver version, or {@code 0} when it is non-numeric. */
  public long getPatchVersion() {
    return parseVersionComponent(DRIVER_VERSION, 2);
  }

  public FipsStatus getFipsStatus() throws SQLException {
    return SqlExceptionMapper.call(
        () -> new FipsStatus(ProtobufApis.coreDriverApi.driverGetFipsStatus().getIsFips()));
  }

  public static void empty() {}

  public static void registerDriver() {
    try {
      DriverManager.registerDriver(INSTANCE);
    } catch (SQLException e) {
      throw new RuntimeException("Failed to register Snowflake JDBC driver", e);
    }
  }

  static {
    NativeLibraryLoader.loadIfPresent();
    INSTANCE = new SnowflakeDriver();
    registerDriver();
  }

  @Override
  public Connection connect(String url, Properties info) throws SQLException {
    boolean autoConnectionUrl = ConnectionOptionsResolver.isAutoConnection(url, info);
    if (!autoConnectionUrl && ConnectionString.hasUnsupportedPrefix(url)) {
      logger.debug(
          "Connect strings must start with jdbc:snowflake:// or equal jdbc:snowflake:auto");
      return null;
    }
    if (autoConnectionUrl) {
      SqlExceptionMapper.call(() -> ConnectionOptionsResolver.resolve(url, info));
    } else if (!ConnectionString.parse(url, info).isValid()) {
      throw new SnowflakeSQLException("Connection string is invalid. Unable to parse.");
    }
    SnowflakeConnectionImpl connection = createConnection(url, info, autoConnectionUrl);
    return Decorators.connection(connection, connection.getTelemetry());
  }

  /** Connects using the {@code jdbc:snowflake:auto} profile resolution. */
  public Connection connect() throws SQLException {
    return connect(AutoConnectionUrl.PREFIX, new Properties());
  }

  private SnowflakeConnectionImpl createConnection(
      String url, Properties info, boolean autoConnectionUrl) throws SQLException {
    // Login happens in the constructor, before @JdbcBoundary can wrap the instance, so translate
    // unchecked carriers here to honor connect()'s throws SQLException contract.
    return SqlExceptionMapper.call(
        () -> {
          try {
            return connectionFactory.create(url, info);
          } catch (RuntimeException e) {
            throw AutoConnectionExceptionMapper.remapMissingProfile(e, autoConnectionUrl);
          }
        });
  }

  @Override
  public boolean acceptsURL(String url) throws SQLException {
    if (url == null) {
      throw new SQLException("URL must not be null");
    }
    return url.startsWith("jdbc:snowflake:");
  }

  @Override
  public DriverPropertyInfo[] getPropertyInfo(String url, Properties info) throws SQLException {
    return SqlExceptionMapper.call(() -> DriverPropertyInfoUtil.getPropertyInfo(url, info));
  }

  @Override
  public int getMajorVersion() {
    return MAJOR_VERSION;
  }

  @Override
  public int getMinorVersion() {
    return MINOR_VERSION;
  }

  @Override
  public boolean jdbcCompliant() {
    // Not fully compliant with the JDBC 4.2 specification.
    return false;
  }

  @Override
  public Logger getParentLogger() {
    // Matches the legacy driver, which returns null rather than a JUL parent logger.
    return null;
  }

  /**
   * Returns the {@code index}-th dot-separated component as a non-negative int, or {@code 0} when
   * absent or non-numeric (e.g. {@code "0-SNAPSHOT"} yields {@code 0}).
   */
  public static int parseVersionComponent(String version, int index) {
    if (version == null || index < 0) {
      return 0;
    }
    String[] parts = version.split("\\.", -1);
    if (index >= parts.length) {
      return 0;
    }
    Matcher matcher = LEADING_DIGITS.matcher(parts[index]);
    return matcher.lookingAt() ? Integer.parseInt(matcher.group()) : 0;
  }
}
