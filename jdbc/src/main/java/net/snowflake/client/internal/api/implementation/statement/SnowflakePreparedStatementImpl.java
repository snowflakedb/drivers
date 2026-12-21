package net.snowflake.client.internal.api.implementation.statement;

import static java.lang.Integer.MAX_VALUE;
import static java.sql.Types.CLOB;
import static net.snowflake.client.internal.util.StringUtil.isNullOrEmpty;

import java.io.InputStream;
import java.io.Reader;
import java.math.BigDecimal;
import java.math.BigInteger;
import java.net.InetAddress;
import java.net.URL;
import java.sql.Array;
import java.sql.Blob;
import java.sql.Clob;
import java.sql.Date;
import java.sql.NClob;
import java.sql.ParameterMetaData;
import java.sql.PreparedStatement;
import java.sql.Ref;
import java.sql.ResultSet;
import java.sql.ResultSetMetaData;
import java.sql.RowId;
import java.sql.SQLException;
import java.sql.SQLXML;
import java.sql.Time;
import java.sql.Timestamp;
import java.sql.Types;
import java.util.Arrays;
import java.util.Calendar;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.TimeZone;
import java.util.function.Function;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.api.statement.SnowflakePreparedStatement;
import net.snowflake.client.internal.api.implementation.connection.InternalSnowflakeConnection;
import net.snowflake.client.internal.api.implementation.exception.CoreException;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.api.implementation.exception.SFSQLFeatureNotSupportedException;
import net.snowflake.client.internal.api.implementation.parameters.Parameter;
import net.snowflake.client.internal.api.implementation.resultset.metadata.DecoratedSnowflakeResultSetMetaDataImpl;
import net.snowflake.client.internal.api.implementation.resultset.metadata.SnowflakeResultSetMetaDataImpl;
import net.snowflake.client.internal.codegen.JdbcBoundary;
import net.snowflake.client.internal.codegen.NoTelemetry;
import net.snowflake.client.internal.core.arrow.ArrowDateUtil;
import net.snowflake.client.internal.core.arrow.converters.DataConversionContext;
import net.snowflake.client.internal.core.arrow.converters.SessionDataConversionContext;
import net.snowflake.client.internal.log.SFLogger;
import net.snowflake.client.internal.log.SFLoggerFactory;
import net.snowflake.client.internal.unicore.CoreDriverApi;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.DriverException;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.PrepareResult;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementPrepareResponse;
import net.snowflake.client.internal.util.HexUtil;
import net.snowflake.client.internal.util.SnowflakeColumnTypes;
import net.snowflake.client.internal.util.StringUtil;

@JdbcBoundary
public class SnowflakePreparedStatementImpl extends SnowflakeStatementImpl
    implements PreparedStatement, SnowflakePreparedStatement {
  private static final SFLogger logger =
      SFLoggerFactory.getLogger(SnowflakePreparedStatementImpl.class);

  private final String sql;
  private final Map<Integer, PreparedStatementBindingSerializer.ParameterValue> parameterValues;
  private final PreparedBatch batch = new PreparedBatch();

  /** Cached prepare result from the server, populated lazily on the first metadata request. */
  // TODO(SNOW-3740751): should we replace proto message with POJO?
  private PrepareResult prepareResult;

  /** Lazily resolved session conversion context, used for TIME binding semantics. */
  private DataConversionContext conversionContext;

  public SnowflakePreparedStatementImpl(
      InternalSnowflakeConnection connection, String sql, CoreDriverApi coreDriverApi) {
    super(connection, coreDriverApi);
    this.sql = sql;
    this.parameterValues = new HashMap<>();
  }

  /** Prepares the statement on the server once and caches the result. */
  private PrepareResult getPrepareResult() {
    checkClosed();
    if (prepareResult == null) {
      try {
        coreDriverApi.statementSetSqlQuery(statementHandle, sql);
        StatementPrepareResponse response = coreDriverApi.statementPrepare(statementHandle);
        prepareResult = response.getResult();
      } catch (CoreException e) {
        // Mirror snowflake-jdbc: some describe failures (DDL, unset bind variables, etc.) are
        // expected and fall back to empty metadata instead of re-issuing describe on every call.
        // The core-facade error is inspected here; anything not ignored is rethrown and translated
        // to a SnowflakeSQLException at the JDBC boundary decorator.
        DriverException error = e.getError();
        int vendorCode = (error != null && error.hasVendorCode()) ? error.getVendorCode() : 0;
        if (!ERROR_CODES_IGNORED_IN_DESCRIBE_MODE.contains(vendorCode)) {
          throw e;
        }
        PrepareResult.Builder builder = PrepareResult.newBuilder();
        String queryId = (error != null && error.hasQueryId()) ? error.getQueryId() : null;
        if (!isNullOrEmpty(queryId)) {
          builder.setQueryId(queryId);
        }
        prepareResult = builder.build();
      }
    }
    return prepareResult;
  }

  /**
   * Live session value of {@code CLIENT_STAGE_ARRAY_BINDING_THRESHOLD} (server default 65280,
   * updatable via {@code ALTER SESSION}). {@code 0} disables stage binding. Used by {@link
   * PreparedBatch} to decide inline-JSON vs stage-CSV binding, mirroring legacy {@code
   * SFStatement}'s {@code session.getArrayBindStageThreshold()} check.
   */
  int stageArrayBindingThreshold() {
    return connection.getParameters().getInt(Parameter.CLIENT_STAGE_ARRAY_BINDING_THRESHOLD);
  }

  /**
   * Whether the server's describe reports this statement as array-bind capable (INSERT-shaped).
   * Triggers the cached prepare, matching legacy {@code executeBatch}, which reads {@code
   * isArrayBindSupported()} off the describe.
   */
  boolean arrayBindSupported() {
    return getPrepareResult().getArrayBindSupported();
  }

  @Override
  public ResultSet executeQuery() {
    checkClosed();
    invalidateConversionContext();
    try (PreparedStatementBindingSerializer.NativeBindings nativeBindings =
        PreparedStatementBindingSerializer.serialize(parameterValues)) {
      executeQueryWithBindings(sql, nativeBindings);
      return decoratedCurrentResultSet();
    }
  }

  @Override
  public int executeUpdate() {
    checkClosed();
    invalidateConversionContext();
    try (PreparedStatementBindingSerializer.NativeBindings nativeBindings =
        PreparedStatementBindingSerializer.serialize(parameterValues)) {
      return executeUpdateWithBindings(sql, nativeBindings);
    }
  }

  @Override
  public long executeLargeUpdate() {
    checkClosed();
    invalidateConversionContext();
    try (PreparedStatementBindingSerializer.NativeBindings nativeBindings =
        PreparedStatementBindingSerializer.serialize(parameterValues)) {
      return executeLargeUpdateWithBindings(sql, nativeBindings);
    }
  }

  @Override
  @NoTelemetry
  public void setNull(int parameterIndex, int sqlType) {
    checkClosed();
    // ANY is the sentinel; addBatch promotes the column to a real type on first non-null.
    setParameter(parameterIndex, SnowflakeType.ANY, null);
  }

  @Override
  @NoTelemetry
  public void setBoolean(int parameterIndex, boolean x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.BOOLEAN, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setByte(int parameterIndex, byte x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.FIXED, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setShort(int parameterIndex, short x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.FIXED, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setInt(int parameterIndex, int x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.FIXED, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setLong(int parameterIndex, long x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.FIXED, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setFloat(int parameterIndex, float x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.REAL, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setDouble(int parameterIndex, double x) {
    checkClosed();
    setParameter(parameterIndex, SnowflakeType.REAL, String.valueOf(x));
  }

  @Override
  @NoTelemetry
  public void setBigDecimal(int parameterIndex, BigDecimal x) {
    checkClosed();
    setNullableParameter(
        parameterIndex, Types.DECIMAL, SnowflakeType.FIXED, x, decimal -> String.valueOf(decimal));
  }

  @Override
  @NoTelemetry
  public void setString(int parameterIndex, String x) {
    checkClosed();
    setNullableParameter(
        parameterIndex, Types.VARCHAR, SnowflakeType.TEXT, x, stringValue -> stringValue);
  }

  @Override
  @NoTelemetry
  public void setBytes(int parameterIndex, byte[] x) {
    checkClosed();
    setNullableParameter(
        parameterIndex, Types.BINARY, SnowflakeType.BINARY, x, bytes -> HexUtil.bytesToHex(bytes));
  }

  @Override
  @NoTelemetry
  public void setDate(int parameterIndex, Date x) {
    checkClosed();
    setDate(parameterIndex, x, TimeZone.getDefault());
  }

  @Override
  @NoTelemetry
  public void setTime(int parameterIndex, Time x) {
    checkClosed();
    DataConversionContext context = conversionContext();
    setNullableParameter(
        parameterIndex,
        Types.TIME,
        SnowflakeType.TIME,
        x,
        time -> String.valueOf(context.timeToNanosOfDay(time)));
  }

  /**
   * Returns this statement's session conversion context, lazily fetching (and caching) the session
   * parameters on first use. The cache is dropped at every execute boundary (see {@link
   * #invalidateConversionContext()}) so a reused statement picks up session-parameter changes,
   * while a single bind cycle of N values still costs only one fetch.
   */
  private DataConversionContext conversionContext() {
    if (conversionContext == null) {
      conversionContext = SessionDataConversionContext.from(connection.getParameters());
    }
    return conversionContext;
  }

  /**
   * Drops the cached conversion context so the next bind cycle re-reads session parameters,
   * matching the old driver's refresh-at-execution granularity.
   *
   * <p>TODO(SNOW-2872484): conversion is currently eager in the typed setters, so we have to
   * invalidate in every execute entry point. The cleaner shape is to store the raw value and
   * convert once inside {@link PreparedStatementBindingSerializer#serialize} (the single bind
   * chokepoint), which would remove the need for these explicit invalidations.
   */
  private void invalidateConversionContext() {
    conversionContext = null;
  }

  @Override
  @NoTelemetry
  public void setTimestamp(int parameterIndex, Timestamp x) {
    checkClosed();
    setTimestampWithType(parameterIndex, x, Types.TIMESTAMP);
  }

  /**
   * Binds a TIMESTAMP value with an explicit Snowflake target type, mirroring snowflake-jdbc's
   * {@code SnowflakePreparedStatementV1.setTimestampWithType}. The value is the instant as an
   * epoch-nanoseconds decimal string (see {@link ArrowDateUtil#timestampToBindString}); {@code
   * TIMESTAMP_LTZ} and {@code TIMESTAMP_NTZ} share the identical numeric string and differ only in
   * the bind type name. A bare {@link Types#TIMESTAMP} resolves to the session's {@code
   * CLIENT_TIMESTAMP_TYPE_MAPPING} (default {@code TIMESTAMP_LTZ}).
   *
   * @param snowflakeType {@link Types#TIMESTAMP} for the mapped default, or {@link
   *     SnowflakeType#EXTRA_TYPES_TIMESTAMP_LTZ} / {@link SnowflakeType#EXTRA_TYPES_TIMESTAMP_NTZ}
   *     to force that type
   */
  private void setTimestampWithType(int parameterIndex, Timestamp x, int snowflakeType) {
    SnowflakeType bindType;
    switch (snowflakeType) {
      case SnowflakeType.EXTRA_TYPES_TIMESTAMP_LTZ:
        bindType = SnowflakeType.TIMESTAMP_LTZ;
        break;
      case SnowflakeType.EXTRA_TYPES_TIMESTAMP_NTZ:
        bindType = SnowflakeType.TIMESTAMP_NTZ;
        break;
      default:
        bindType = mappedTimestampBindType();
        break;
    }
    setNullableParameter(
        parameterIndex, Types.TIMESTAMP, bindType, x, ArrowDateUtil::timestampToBindString);
  }

  @Override
  @NoTelemetry
  public void setAsciiStream(int parameterIndex, InputStream x, int length) {
    throw new SFSQLFeatureNotSupportedException("setAsciiStream not supported");
  }

  @Override
  @NoTelemetry
  public void setUnicodeStream(int parameterIndex, InputStream x, int length) {
    throw new SFSQLFeatureNotSupportedException("setUnicodeStream not supported");
  }

  @Override
  @NoTelemetry
  public void setBinaryStream(int parameterIndex, InputStream x, int length) {
    throw new SFSQLFeatureNotSupportedException("setBinaryStream not supported");
  }

  @Override
  @NoTelemetry
  public void clearParameters() {
    checkClosed();
    logger.debug("Clearing prepared parameters: binds={}", parameterValues.size());
    parameterValues.clear();
  }

  @Override
  @NoTelemetry
  public void setObject(int parameterIndex, Object x, int targetSqlType) {
    checkClosed();
    if (x == null) {
      setNull(parameterIndex, targetSqlType);
      return;
    }
    if (targetSqlType == Types.DATE) {
      if (!(x instanceof Date)) {
        throw new SFSQLException(
            "Invalid parameter type for DATE at index "
                + parameterIndex
                + ": "
                + x.getClass().getCanonicalName());
      }
      setDate(parameterIndex, (Date) x);
      return;
    }
    if (targetSqlType == Types.TIME) {
      if (!(x instanceof Time)) {
        throw new SFSQLException(
            "Invalid parameter type for TIME at index "
                + parameterIndex
                + ": "
                + x.getClass().getCanonicalName());
      }
      setTime(parameterIndex, (Time) x);
      return;
    }
    if (targetSqlType == Types.TIMESTAMP) {
      if (!(x instanceof Timestamp)) {
        throw new SFSQLException(
            "Invalid parameter type for TIMESTAMP at index "
                + parameterIndex
                + ": "
                + x.getClass().getCanonicalName());
      }
      setTimestamp(parameterIndex, (Timestamp) x);
      return;
    }
    // EXTRA_TYPES_TIMESTAMP_LTZ / _NTZ force that concrete timestamp type. Legacy has no
    // EXTRA_TYPES_TIMESTAMP_TZ branch here — a TZ is only bindable via the Calendar overload — so
    // it is intentionally absent (SnowflakePreparedStatementV1.setObject :470-472).
    if (targetSqlType == SnowflakeType.EXTRA_TYPES_TIMESTAMP_LTZ
        || targetSqlType == SnowflakeType.EXTRA_TYPES_TIMESTAMP_NTZ) {
      if (!(x instanceof Timestamp)) {
        throw new SFSQLException(
            "Invalid parameter type for TIMESTAMP at index "
                + parameterIndex
                + ": "
                + x.getClass().getCanonicalName());
      }
      setTimestampWithType(parameterIndex, (Timestamp) x, targetSqlType);
      return;
    }
    SnowflakeType bindType = sqlTypeToBindType(targetSqlType);
    if (bindType == SnowflakeType.BINARY && x instanceof byte[]) {
      setBytes(parameterIndex, (byte[]) x);
      return;
    }
    if (x instanceof InetAddress) {
      // InetAddress.toString() is "/192.168.0.1" or "hostname/address", which ?::IPADDRESS rejects.
      setParameter(parameterIndex, bindType, ((InetAddress) x).getHostAddress());
      return;
    }
    setParameter(parameterIndex, bindType, x);
  }

  @Override
  @NoTelemetry
  public void setObject(int parameterIndex, Object x) {
    checkClosed();
    if (x == null) {
      setNull(parameterIndex, Types.NULL);
      return;
    }
    if (x instanceof String) {
      setString(parameterIndex, (String) x);
      return;
    }
    if (x instanceof InetAddress) {
      // Bound as text; the server casts it to IPADDRESS.
      setString(parameterIndex, ((InetAddress) x).getHostAddress());
      return;
    }
    if (x instanceof Boolean) {
      setBoolean(parameterIndex, (Boolean) x);
      return;
    }
    if (x instanceof Short) {
      setShort(parameterIndex, (Short) x);
      return;
    }
    if (x instanceof Integer) {
      setInt(parameterIndex, (Integer) x);
      return;
    }
    if (x instanceof Long) {
      setLong(parameterIndex, (Long) x);
      return;
    }
    if (x instanceof Float) {
      setFloat(parameterIndex, (Float) x);
      return;
    }
    if (x instanceof Double) {
      setDouble(parameterIndex, (Double) x);
      return;
    }
    if (x instanceof BigDecimal) {
      setBigDecimal(parameterIndex, (BigDecimal) x);
      return;
    }
    if (x instanceof BigInteger) {
      setBigInteger(parameterIndex, (BigInteger) x);
      return;
    }
    if (x instanceof byte[]) {
      setBytes(parameterIndex, (byte[]) x);
      return;
    }
    if (x instanceof Date) {
      setDate(parameterIndex, (Date) x);
      return;
    }
    if (x instanceof Time) {
      setTime(parameterIndex, (Time) x);
      return;
    }
    // java.sql.Timestamp is NOT a java.sql.Date (both extend java.util.Date), so it does not match
    // the instanceof Date branch above; it binds as the mapped TIMESTAMP type, mirroring legacy's
    // dedicated instanceof Timestamp branch (SnowflakePreparedStatementV1.setObject :553).
    if (x instanceof Timestamp) {
      setTimestamp(parameterIndex, (Timestamp) x);
      return;
    }
    logger.warn(
        "Unsupported prepared parameter value type: index={}, type={}",
        parameterIndex,
        x.getClass().getCanonicalName());
    throw SFSQLException.fromErrorCode(
        ErrorCode.DATA_TYPE_NOT_SUPPORTED, "Object type: " + x.getClass());
  }

  @Override
  public boolean execute() {
    checkClosed();
    invalidateConversionContext();
    try (PreparedStatementBindingSerializer.NativeBindings nativeBindings =
        PreparedStatementBindingSerializer.serialize(parameterValues)) {
      return executeWithBindings(sql, nativeBindings);
    }
  }

  @Override
  @NoTelemetry
  public void addBatch() {
    checkClosed();
    batch.addRow(parameterValues);
  }

  @Override
  public void clearBatch() {
    super.clearBatch();
    batch.clear();
  }

  @Override
  public void addBatch(String sql) {
    throw sqlOverloadUnsupported(sql);
  }

  @Override
  public int executeUpdate(String sql) {
    throw sqlOverloadUnsupported(sql);
  }

  @Override
  public boolean execute(String sql) {
    throw sqlOverloadUnsupported(sql);
  }

  @Override
  public int executeUpdate(String sql, int autoGeneratedKeys) {
    throw new SFSQLFeatureNotSupportedException("executeUpdate with a SQL string not supported");
  }

  @Override
  public int executeUpdate(String sql, int[] columnIndexes) {
    throw new SFSQLFeatureNotSupportedException("executeUpdate with a SQL string not supported");
  }

  @Override
  public int executeUpdate(String sql, String[] columnNames) {
    throw new SFSQLFeatureNotSupportedException("executeUpdate with a SQL string not supported");
  }

  @Override
  public boolean execute(String sql, int autoGeneratedKeys) {
    throw new SFSQLFeatureNotSupportedException("execute with a SQL string not supported");
  }

  @Override
  public boolean execute(String sql, int[] columnIndexes) {
    throw new SFSQLFeatureNotSupportedException("execute with a SQL string not supported");
  }

  @Override
  public boolean execute(String sql, String[] columnNames) {
    throw new SFSQLFeatureNotSupportedException("execute with a SQL string not supported");
  }

  private static SFSQLException sqlOverloadUnsupported(String sql) {
    return SFSQLException.fromErrorCode(
        ErrorCode.UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API, StringUtil.truncateSql(sql));
  }

  @Override
  public int[] executeBatch() {
    checkClosed();
    invalidateConversionContext();
    long[] expanded = batch.executeAll(this, sql);
    int[] result = new int[expanded.length];
    for (int i = 0; i < expanded.length; i++) {
      result[i] = toBatchInt(expanded[i]);
    }
    return result;
  }

  @Override
  public long[] executeLargeBatch() {
    checkClosed();
    invalidateConversionContext();
    return batch.executeAll(this, sql);
  }

  @Override
  @NoTelemetry
  public void setCharacterStream(int parameterIndex, Reader reader, int length) {
    throw new SFSQLFeatureNotSupportedException("setCharacterStream not supported");
  }

  @Override
  @NoTelemetry
  public void setRef(int parameterIndex, Ref x) {
    throw new SFSQLFeatureNotSupportedException("setRef not supported");
  }

  @Override
  @NoTelemetry
  public void setBlob(int parameterIndex, Blob x) {
    throw new SFSQLFeatureNotSupportedException("setBlob not supported");
  }

  @Override
  @NoTelemetry
  public void setClob(int parameterIndex, Clob x) {
    if (x == null) {
      setNull(parameterIndex, CLOB);
    } else {
      try {
        long length = x.length();
        if (length > MAX_VALUE) {
          throw new SFSQLException(
              "CLOB length " + length + " exceeds the maximum supported size.");
        }
        // SerialClob (and most Clob impls) reject getSubString(1, 0) on an empty CLOB, so bind an
        // empty string directly instead of calling getSubString for a zero-length value.
        setString(parameterIndex, length == 0 ? "" : x.getSubString(1, (int) length));
      } catch (SQLException e) {
        throw new SFSQLException("Failed to read CLOB value: " + e.getMessage(), e);
      }
    }
  }

  @Override
  @NoTelemetry
  public void setArray(int parameterIndex, Array x) {
    throw new SFSQLFeatureNotSupportedException("setArray not supported");
  }

  @Override
  public ResultSetMetaData getMetaData() {
    PrepareResult result = getPrepareResult();
    return new DecoratedSnowflakeResultSetMetaDataImpl(
        SnowflakeResultSetMetaDataImpl.from(
            result.getQueryId(), result.getColumnsList(), conversionContext()),
        connection.getTelemetry());
  }

  @Override
  @NoTelemetry
  public void setDate(int parameterIndex, Date x, Calendar cal) {
    checkClosed();
    setDate(parameterIndex, x, cal == null ? TimeZone.getDefault() : cal.getTimeZone());
  }

  /**
   * Binds a DATE value, mirroring snowflake-jdbc's {@code setDate}: the server receives sfType
   * {@code "DATE"} with the value being milliseconds-since-epoch in {@code tz}, after applying the
   * Julian→Gregorian correction for pre-1582-10-05 dates. {@code tz} is the JVM default for {@code
   * setDate(int, Date)} and the Calendar's timezone for {@code setDate(int, Date, Calendar)}.
   */
  private void setDate(int parameterIndex, Date x, TimeZone tz) {
    setNullableParameter(
        parameterIndex,
        Types.DATE,
        SnowflakeType.DATE,
        x,
        date -> String.valueOf(ArrowDateUtil.dateToBindMillis(date, tz)));
  }

  @Override
  @NoTelemetry
  public void setTime(int parameterIndex, Time x, Calendar cal) {
    setTime(parameterIndex, x);
  }

  /**
   * Binds a TIMESTAMP value using the given Calendar's timezone, mirroring snowflake-jdbc's {@code
   * SnowflakePreparedStatementV1.setTimestamp(int, Timestamp, Calendar)}. The target type is the
   * session's {@code CLIENT_TIMESTAMP_TYPE_MAPPING} (default {@code TIMESTAMP_LTZ}); the Calendar
   * overload never accepts an explicit type. For {@code TIMESTAMP_TZ} the instant is kept as-is and
   * the Calendar offset is stored as a separate offset code (the only way to bind a TZ); for {@code
   * TIMESTAMP_LTZ}/{@code TIMESTAMP_NTZ} the instant is shifted by the Calendar offset. Neither
   * branch applies the Julian→Gregorian correction. A null Calendar falls back to the JVM default
   * zone, matching {@link #setDate(int, Date, Calendar)}.
   */
  @Override
  @NoTelemetry
  public void setTimestamp(int parameterIndex, Timestamp x, Calendar cal) {
    checkClosed();
    SnowflakeType bindType = mappedTimestampBindType();
    TimeZone tz = cal == null ? TimeZone.getDefault() : cal.getTimeZone();
    String value;
    if (x == null) {
      value = null;
    } else if (bindType == SnowflakeType.TIMESTAMP_TZ) {
      value = ArrowDateUtil.timestampTzToBindString(x, tz);
    } else {
      value = ArrowDateUtil.timestampWithCalendarToBindString(x, tz);
    }
    setParameter(parameterIndex, bindType, value);
  }

  @Override
  @NoTelemetry
  public void setNull(int parameterIndex, int sqlType, String typeName) {
    setNull(parameterIndex, sqlType);
  }

  @Override
  @NoTelemetry
  public void setURL(int parameterIndex, URL x) {
    throw new SFSQLFeatureNotSupportedException("setURL not supported");
  }

  @Override
  public ParameterMetaData getParameterMetaData() {
    PrepareResult prepareResult = getPrepareResult();
    return new DecoratedSnowflakeParameterMetadataImpl(
        (SnowflakeParameterMetadataImpl)
            SnowflakeParameterMetadataImpl.from(prepareResult.getBindsList()),
        getConnectionInternal().getTelemetry());
  }

  @Override
  @NoTelemetry
  public void setRowId(int parameterIndex, RowId x) {
    throw new SFSQLFeatureNotSupportedException("setRowId not supported");
  }

  @Override
  @NoTelemetry
  public void setNString(int parameterIndex, String value) {
    setString(parameterIndex, value);
  }

  @Override
  @NoTelemetry
  public void setNCharacterStream(int parameterIndex, Reader value, long length) {
    throw new SFSQLFeatureNotSupportedException("setNCharacterStream not supported");
  }

  @Override
  @NoTelemetry
  public void setNClob(int parameterIndex, NClob value) {
    throw new SFSQLFeatureNotSupportedException("setNClob not supported");
  }

  @Override
  @NoTelemetry
  public void setClob(int parameterIndex, Reader reader, long length) {
    throw new SFSQLFeatureNotSupportedException("setClob not supported");
  }

  @Override
  @NoTelemetry
  public void setBlob(int parameterIndex, InputStream inputStream, long length) {
    throw new SFSQLFeatureNotSupportedException("setBlob not supported");
  }

  @Override
  @NoTelemetry
  public void setNClob(int parameterIndex, Reader reader, long length) {
    throw new SFSQLFeatureNotSupportedException("setNClob not supported");
  }

  @Override
  @NoTelemetry
  public void setSQLXML(int parameterIndex, SQLXML xmlObject) {
    throw new SFSQLFeatureNotSupportedException("setSQLXML not supported");
  }

  @Override
  @NoTelemetry
  public void setObject(int parameterIndex, Object x, int targetSqlType, int scaleOrLength) {
    setObject(parameterIndex, x, targetSqlType);
  }

  @Override
  @NoTelemetry
  public void setAsciiStream(int parameterIndex, InputStream x, long length) {
    throw new SFSQLFeatureNotSupportedException("setAsciiStream not supported");
  }

  @Override
  @NoTelemetry
  public void setBinaryStream(int parameterIndex, InputStream x, long length) {
    throw new SFSQLFeatureNotSupportedException("setBinaryStream not supported");
  }

  @Override
  @NoTelemetry
  public void setCharacterStream(int parameterIndex, Reader reader, long length) {
    throw new SFSQLFeatureNotSupportedException("setCharacterStream not supported");
  }

  @Override
  @NoTelemetry
  public void setAsciiStream(int parameterIndex, InputStream x) {
    throw new SFSQLFeatureNotSupportedException("setAsciiStream not supported");
  }

  @Override
  @NoTelemetry
  public void setBinaryStream(int parameterIndex, InputStream x) {
    throw new SFSQLFeatureNotSupportedException("setBinaryStream not supported");
  }

  @Override
  @NoTelemetry
  public void setCharacterStream(int parameterIndex, Reader reader) {
    throw new SFSQLFeatureNotSupportedException("setCharacterStream not supported");
  }

  @Override
  @NoTelemetry
  public void setNCharacterStream(int parameterIndex, Reader value) {
    throw new SFSQLFeatureNotSupportedException("setNCharacterStream not supported");
  }

  @Override
  @NoTelemetry
  public void setClob(int parameterIndex, Reader reader) {
    throw new SFSQLFeatureNotSupportedException("setClob not supported");
  }

  @Override
  @NoTelemetry
  public void setBlob(int parameterIndex, InputStream inputStream) {
    throw new SFSQLFeatureNotSupportedException("setBlob not supported");
  }

  @Override
  @NoTelemetry
  public void setNClob(int parameterIndex, Reader reader) {
    throw new SFSQLFeatureNotSupportedException("setNClob not supported");
  }

  private void setParameter(int parameterIndex, SnowflakeType bindType, Object value) {
    if (parameterIndex < 1) {
      logger.warn("Invalid prepared parameter index: index={}", parameterIndex);
      throw new SFSQLException("Invalid parameter index: " + parameterIndex);
    }
    // Every bound value is retained and shipped to the server keyed by index; the server owns
    // placeholder analysis (count, positional/numeric style, over/under-binding).
    // Boxed primitives passed through setObject must be stringified before they reach the
    // serializer (which rejects non-String values).
    String normalized = Objects.toString(value, null);
    parameterValues.put(
        parameterIndex,
        new PreparedStatementBindingSerializer.ParameterValue(bindType, normalized));
    logger.debug(
        "Prepared parameter set: index={}, bindType={}, isNull={}",
        parameterIndex,
        bindType,
        value == null);
  }

  private <T> void setNullableParameter(
      int parameterIndex,
      int sqlType,
      SnowflakeType bindType,
      T value,
      Function<T, String> serializer) {
    if (value == null) {
      // Preserve the typed bind type for the typed setX-with-null path. The generic
      // setNull(idx, sqlType) entry point still maps to "ANY" (matches reference); this avoids
      // silently widening every typed null to ANY when the user clearly intended a typed
      // column.
      setParameter(parameterIndex, bindType, null);
      return;
    }
    setParameter(parameterIndex, bindType, serializer.apply(value));
  }

  /**
   * Resolves the session's {@code CLIENT_TIMESTAMP_TYPE_MAPPING} to the bind type for a bare {@code
   * TIMESTAMP} (only ever {@link SnowflakeType#TIMESTAMP_LTZ} or {@link
   * SnowflakeType#TIMESTAMP_NTZ}; defaults to LTZ).
   */
  private SnowflakeType mappedTimestampBindType() {
    // CLIENT_TIMESTAMP_TYPE_MAPPING is a lowercase wire name (e.g. timestamp_ntz).
    SnowflakeType mapped =
        SnowflakeColumnTypes.fromStringOrNull(conversionContext().getTimestampMappedType());
    return mapped != null ? mapped : SnowflakeType.TIMESTAMP_LTZ;
  }

  private static SnowflakeType sqlTypeToBindType(int sqlType) {
    switch (sqlType) {
      case Types.BOOLEAN:
      case Types.BIT:
        return SnowflakeType.BOOLEAN;
      case Types.TINYINT:
      case Types.SMALLINT:
      case Types.INTEGER:
      case Types.BIGINT:
      case Types.NUMERIC:
      case Types.DECIMAL:
        return SnowflakeType.FIXED;
      case Types.FLOAT:
      case Types.REAL:
      case Types.DOUBLE:
        return SnowflakeType.REAL;
      case Types.BINARY:
      case Types.VARBINARY:
      case Types.LONGVARBINARY:
      case Types.BLOB:
        return SnowflakeType.BINARY;
      case SnowflakeType.EXTRA_TYPES_TIMESTAMP_LTZ:
        return SnowflakeType.TIMESTAMP_LTZ;
      case SnowflakeType.EXTRA_TYPES_TIMESTAMP_NTZ:
        return SnowflakeType.TIMESTAMP_NTZ;
      case SnowflakeType.EXTRA_TYPES_TIMESTAMP_TZ:
        return SnowflakeType.TIMESTAMP_TZ;
      default:
        return SnowflakeType.TEXT;
    }
  }

  @Override
  public ResultSet executeAsyncQuery() {
    checkClosed();
    invalidateConversionContext();
    try (PreparedStatementBindingSerializer.NativeBindings nativeBindings =
        PreparedStatementBindingSerializer.serialize(parameterValues)) {
      return executeAsyncQueryWithBindings(sql, nativeBindings.bindings());
    }
  }

  @Override
  @NoTelemetry
  public void setBigInteger(int parameterIndex, BigInteger x) {
    checkClosed();
    setNullableParameter(
        parameterIndex, Types.BIGINT, SnowflakeType.FIXED, x, integer -> String.valueOf(integer));
  }

  @Override
  public <T> void setMap(int parameterIndex, Map<String, T> map, int type) {
    throw new SFSQLFeatureNotSupportedException("setMap not supported");
  }

  // =========================================================================
  // Constants ported from snowflake-jdbc
  // =========================================================================

  /** Error code returned when describing a statement that is binding table name */
  private static final int ERROR_CODE_TABLE_BIND_VARIABLE_NOT_SET = 2128;

  /** Error code when preparing statement with binding object names */
  private static final int ERROR_CODE_OBJECT_BIND_NOT_SET = 2129;

  /** Error code returned when describing a ddl command */
  private static final int ERROR_CODE_STATEMENT_CANNOT_BE_PREPARED = 7;

  /** snow-44393 Workaround for compiler cannot prepare to_timestamp(?, 3) */
  private static final int ERROR_CODE_FORMAT_ARGUMENT_NOT_STRING = 1026;

  /** Error codes that should not lead to an exception in describe mode. */
  private static final Set<Integer> ERROR_CODES_IGNORED_IN_DESCRIBE_MODE =
      new HashSet<>(
          Arrays.asList(
              ERROR_CODE_TABLE_BIND_VARIABLE_NOT_SET,
              ERROR_CODE_STATEMENT_CANNOT_BE_PREPARED,
              ERROR_CODE_OBJECT_BIND_NOT_SET,
              ERROR_CODE_FORMAT_ARGUMENT_NOT_STRING));
}
