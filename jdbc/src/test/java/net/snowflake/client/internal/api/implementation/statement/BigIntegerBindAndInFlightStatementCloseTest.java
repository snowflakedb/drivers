package net.snowflake.client.internal.api.implementation.statement;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.ArgumentMatchers.isNull;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.verifyNoInteractions;
import static org.mockito.Mockito.when;

import java.lang.reflect.Field;
import java.math.BigDecimal;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.sql.CallableStatement;
import java.sql.PreparedStatement;
import java.sql.ResultSet;
import java.sql.SQLException;
import java.sql.Statement;
import java.sql.Types;
import java.time.ZoneId;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.stream.Stream;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.exception.SnowflakeSQLException;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.api.statement.SnowflakePreparedStatement;
import net.snowflake.client.internal.api.decorator.Telemetry;
import net.snowflake.client.internal.api.implementation.connection.InternalSnowflakeConnection;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.api.implementation.parameters.ParametersRegistry;
import net.snowflake.client.internal.api.implementation.resultset.InternalResultSet;
import net.snowflake.client.internal.api.implementation.statement.PreparedStatementBindingSerializer.ParameterValue;
import net.snowflake.client.internal.unicore.CoreDriverApi;
import net.snowflake.client.internal.unicore.CoreLoggingBridge;
import net.snowflake.client.internal.unicore.NativeLibraryLoader;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ConnectionHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ExecuteQueryResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.MultiStatementResult;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.PrepareResult;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetDescriptor;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetGetStreamResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetReleaseResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementNewResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementPrepareResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementReleaseResponse;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.parallel.Isolated;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;
import org.junit.jupiter.params.provider.ValueSource;

@Isolated("exercises NativeLibraryLoader loaded flag for CoreLoggingBridge.flushLogs")
class BigIntegerBindAndInFlightStatementCloseTest {

  private static final BigInteger MAX_38_DIGIT_BIG_INTEGER =
      new BigInteger("99999999999999999999999999999999999999");
  private static final BigInteger MIN_38_DIGIT_BIG_INTEGER = MAX_38_DIGIT_BIG_INTEGER.negate();
  private static final long INSERT_TYPE_ID = 0x3000L + 0x100L;

  private final ConnectionHandle connHandle =
      ConnectionHandle.newBuilder().setId(1).setMagic(100).build();
  private final StatementHandle stmtHandle =
      StatementHandle.newBuilder().setId(10).setMagic(1000).build();
  private final ResultSetHandle rsHandle =
      ResultSetHandle.newBuilder().setId(99).setMagic(9900).build();

  private CoreDriverApi mockCoreApi;
  private InternalSnowflakeConnection mockConnection;

  @BeforeEach
  void setUp() throws Exception {
    mockCoreApi = mock(CoreDriverApi.class);
    mockConnection = mock(InternalSnowflakeConnection.class);
    when(mockConnection.getHandle()).thenReturn(connHandle);
    when(mockConnection.getParameters()).thenReturn(ParametersRegistry.EMPTY);
    when(mockConnection.getTelemetry()).thenReturn(Telemetry.NOOP);
    when(mockCoreApi.statementNew(any()))
        .thenReturn(StatementNewResponse.newBuilder().setStmtHandle(stmtHandle).build());
    when(mockCoreApi.statementRelease(any()))
        .thenReturn(StatementReleaseResponse.getDefaultInstance());
    when(mockCoreApi.resultSetRelease(any()))
        .thenReturn(ResultSetReleaseResponse.getDefaultInstance());
    when(mockCoreApi.statementPrepare(any()))
        .thenReturn(
            StatementPrepareResponse.newBuilder()
                .setResult(PrepareResult.newBuilder().setArrayBindSupported(true))
                .build());
  }

  private static Stream<Arguments> bigIntegerTypedSetObjectCases() {
    return Stream.of(
        Arguments.of(MAX_38_DIGIT_BIG_INTEGER, Types.BIGINT, SnowflakeType.FIXED),
        Arguments.of(MIN_38_DIGIT_BIG_INTEGER, Types.NUMERIC, SnowflakeType.FIXED),
        Arguments.of(BigInteger.ZERO, Types.DECIMAL, SnowflakeType.FIXED),
        Arguments.of(
            BigInteger.valueOf(Long.MAX_VALUE).add(BigInteger.ONE),
            Types.INTEGER,
            SnowflakeType.FIXED),
        Arguments.of(MAX_38_DIGIT_BIG_INTEGER, Types.VARCHAR, SnowflakeType.TEXT));
  }

  @ParameterizedTest(name = "value={0}, targetSqlType={1} -> {2}")
  @MethodSource("bigIntegerTypedSetObjectCases")
  void shouldBindBigIntegerAcrossSetBigIntegerAndSetObjectOverloadsWithoutTelemetry(
      BigInteger value, int targetSqlType, SnowflakeType expectedBindType) throws Exception {
    Telemetry spyTelemetry = mock(Telemetry.class);
    SnowflakePreparedStatementImpl rawPs =
        new SnowflakePreparedStatementImpl(mockConnection, "INSERT INTO t VALUES (?)", mockCoreApi);
    try (PreparedStatement decoratedPs =
        new DecoratedSnowflakePreparedStatementImpl(rawPs, spyTelemetry)) {
      SnowflakePreparedStatement sfPs = decoratedPs.unwrap(SnowflakePreparedStatement.class);

      sfPs.setBigInteger(1, value);
      ParameterValue directParam = parameterMap(rawPs).get(Integer.valueOf(1));
      assertEquals(SnowflakeType.FIXED, directParam.bindType());
      assertEquals(value.toString(), directParam.value());

      decoratedPs.setObject(2, value);
      ParameterValue untypedObjParam = parameterMap(rawPs).get(Integer.valueOf(2));
      assertEquals(SnowflakeType.FIXED, untypedObjParam.bindType());
      assertEquals(value.toString(), untypedObjParam.value());

      decoratedPs.setObject(3, value, targetSqlType);
      ParameterValue threeArgParam = parameterMap(rawPs).get(Integer.valueOf(3));
      assertEquals(expectedBindType, threeArgParam.bindType());
      assertEquals(value.toString(), threeArgParam.value());

      decoratedPs.setObject(4, value, targetSqlType, 0);
      ParameterValue fourArgParam = parameterMap(rawPs).get(Integer.valueOf(4));
      assertEquals(expectedBindType, fourArgParam.bindType());
      assertEquals(value.toString(), fourArgParam.value());

      sfPs.setBigInteger(5, null);
      ParameterValue typedNullParam = parameterMap(rawPs).get(Integer.valueOf(5));
      assertEquals(SnowflakeType.FIXED, typedNullParam.bindType());
      assertNull(typedNullParam.value());

      decoratedPs.setObject(6, null);
      ParameterValue untypedNullParam = parameterMap(rawPs).get(Integer.valueOf(6));
      assertEquals(SnowflakeType.ANY, untypedNullParam.bindType());
      assertNull(untypedNullParam.value());

      verifyNoInteractions(spyTelemetry);
    }

    SnowflakeCallableStatementImpl rawCs =
        new SnowflakeCallableStatementImpl(mockConnection, "{call proc_big_int(?)}", mockCoreApi);
    try (CallableStatement decoratedCs =
        new DecoratedSnowflakeCallableStatementImpl(rawCs, spyTelemetry)) {
      decoratedCs.unwrap(SnowflakePreparedStatement.class).setBigInteger(1, value);
      ParameterValue callableParam = parameterMap(rawCs).get(Integer.valueOf(1));
      assertEquals(SnowflakeType.FIXED, callableParam.bindType());
      assertEquals(value.toString(), callableParam.value());
    }
  }

  @ParameterizedTest
  @ValueSource(
      ints = {
        Types.DATE,
        Types.TIME,
        Types.TIMESTAMP,
        SnowflakeType.EXTRA_TYPES_TIMESTAMP_LTZ,
        SnowflakeType.EXTRA_TYPES_TIMESTAMP_NTZ
      })
  void shouldRejectBigIntegerForTemporalTargetSqlTypesAndValidateHandleAndIndexBounds(
      int temporalSqlType) throws Exception {
    Telemetry spyTelemetry = mock(Telemetry.class);
    SnowflakePreparedStatementImpl rawPs =
        new SnowflakePreparedStatementImpl(mockConnection, "INSERT INTO t VALUES (?)", mockCoreApi);
    try (PreparedStatement decoratedPs =
        new DecoratedSnowflakePreparedStatementImpl(rawPs, spyTelemetry)) {
      SnowflakePreparedStatement sfPs = decoratedPs.unwrap(SnowflakePreparedStatement.class);

      SQLException temporalEx =
          assertThrows(
              SQLException.class,
              () -> decoratedPs.setObject(1, MAX_38_DIGIT_BIG_INTEGER, temporalSqlType));
      assertNull(temporalEx.getSQLState());
      assertEquals(0, temporalEx.getErrorCode());
      assertTrue(temporalEx.getMessage().contains("java.math.BigInteger"), temporalEx.getMessage());

      SQLException zeroIndexEx =
          assertThrows(SQLException.class, () -> sfPs.setBigInteger(0, BigInteger.ONE));
      assertNull(zeroIndexEx.getSQLState());
      assertEquals(0, zeroIndexEx.getErrorCode());
      assertEquals("Invalid parameter index: 0", zeroIndexEx.getMessage());

      SQLException negativeIndexEx =
          assertThrows(SQLException.class, () -> sfPs.setBigInteger(-3, BigInteger.ONE));
      assertNull(negativeIndexEx.getSQLState());
      assertEquals(0, negativeIndexEx.getErrorCode());
      assertEquals("Invalid parameter index: -3", negativeIndexEx.getMessage());

      when(mockConnection.isClosed()).thenReturn(true);
      SQLException connClosedEx =
          assertThrows(SQLException.class, () -> sfPs.setBigInteger(1, BigInteger.TEN));
      assertEquals(ErrorCode.CONNECTION_CLOSED.getMessageCode(), connClosedEx.getErrorCode());
      assertEquals(ErrorCode.CONNECTION_CLOSED.getSqlState(), connClosedEx.getSQLState());
      when(mockConnection.isClosed()).thenReturn(false);

      decoratedPs.close();
      SQLException stmtClosedEx =
          assertThrows(SQLException.class, () -> sfPs.setBigInteger(1, BigInteger.TEN));
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), stmtClosedEx.getErrorCode());
      assertNull(stmtClosedEx.getSQLState());

      SQLException objStmtClosedEx =
          assertThrows(
              SQLException.class, () -> decoratedPs.setObject(1, MAX_38_DIGIT_BIG_INTEGER));
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), objStmtClosedEx.getErrorCode());
      assertNull(objStmtClosedEx.getSQLState());
    }
  }

  @Test
  @SuppressWarnings("unchecked")
  void shouldAccumulateAndSerializeBigIntegerBatchColumnsAndRejectMixedNonNumericTypes()
      throws Exception {
    SnowflakePreparedStatementImpl rawPs =
        new SnowflakePreparedStatementImpl(mockConnection, "INSERT INTO t VALUES (?)", mockCoreApi);
    try (PreparedStatement decoratedPs =
        new DecoratedSnowflakePreparedStatementImpl(rawPs, Telemetry.NOOP)) {
      SnowflakePreparedStatement sfPs = decoratedPs.unwrap(SnowflakePreparedStatement.class);

      decoratedPs.setNull(1, Types.BIGINT);
      decoratedPs.addBatch();

      sfPs.setBigInteger(1, null);
      decoratedPs.addBatch();

      decoratedPs.setLong(1, 42L);
      decoratedPs.addBatch();

      decoratedPs.setInt(1, -7);
      decoratedPs.addBatch();

      decoratedPs.setBigDecimal(1, new BigDecimal("12345"));
      decoratedPs.addBatch();

      sfPs.setBigInteger(1, MAX_38_DIGIT_BIG_INTEGER);
      decoratedPs.addBatch();

      decoratedPs.setObject(1, MIN_38_DIGIT_BIG_INTEGER);
      decoratedPs.addBatch();

      PreparedBatch batch = preparedBatch(rawPs);
      assertEquals(7, batch.size());

      Map<Integer, ParameterValue> columns = batchColumns(batch);
      ParameterValue col1 = columns.get(Integer.valueOf(1));
      assertEquals(SnowflakeType.FIXED, col1.bindType());
      List<String> values = (List<String>) col1.value();
      assertEquals(7, values.size());
      assertNull(values.get(0));
      assertNull(values.get(1));
      assertEquals("42", values.get(2));
      assertEquals("-7", values.get(3));
      assertEquals("12345", values.get(4));
      assertEquals(MAX_38_DIGIT_BIG_INTEGER.toString(), values.get(5));
      assertEquals(MIN_38_DIGIT_BIG_INTEGER.toString(), values.get(6));

      byte[] csvBytes = PreparedStatementCsvBindings.buildCsv(columns, 7);
      String expectedCsv =
          "\n"
              + "\n"
              + "\"42\"\n"
              + "\"-7\"\n"
              + "\"12345\"\n"
              + "\""
              + MAX_38_DIGIT_BIG_INTEGER
              + "\"\n"
              + "\""
              + MIN_38_DIGIT_BIG_INTEGER
              + "\"\n";
      assertArrayEquals(expectedCsv.getBytes(StandardCharsets.UTF_8), csvBytes);
      assertEquals(
          MAX_38_DIGIT_BIG_INTEGER.toString(),
          PreparedStatementCsvBindings.formatStageValue(
              SnowflakeType.FIXED, MAX_38_DIGIT_BIG_INTEGER.toString(), ZoneId.of("UTC")));

      decoratedPs.setString(1, "not-a-number");
      SQLException mixedTextEx = assertThrows(SQLException.class, decoratedPs::addBatch);
      assertEquals(
          ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED.getMessageCode(),
          mixedTextEx.getErrorCode());
      assertEquals(
          ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED.getSqlState(), mixedTextEx.getSQLState());
      assertEquals(
          "Array bind for values with mixed types not supported. Previous type: JAVA_BIGDECIMAL,"
              + " Current type: JAVA_STRING at Column: 1, Row: 8.",
          mixedTextEx.getMessage());
      assertEquals(7, batch.size());

      decoratedPs.setDouble(1, 3.14);
      SQLException mixedRealEx = assertThrows(SQLException.class, decoratedPs::addBatch);
      assertEquals(
          ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED.getMessageCode(),
          mixedRealEx.getErrorCode());
      assertEquals(
          ErrorCode.ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED.getSqlState(), mixedRealEx.getSQLState());
      assertEquals(
          "Array bind for values with mixed types not supported. Previous type: JAVA_BIGDECIMAL,"
              + " Current type: JAVA_DOUBLE at Column: 1, Row: 8.",
          mixedRealEx.getMessage());
    }
  }

  @Test
  void shouldReleaseResultSetAndResetMultiStatementStateWhenClosedInFlightOnExecuteQuery()
      throws Exception {
    CountDownLatch executing = new CountDownLatch(1);
    CountDownLatch closed = new CountDownLatch(1);
    @SuppressWarnings("unchecked")
    Future<ExecuteQueryResponse> query = mock(Future.class);
    when(query.get())
        .thenAnswer(
            invocation -> {
              executing.countDown();
              assertTrue(closed.await(10, TimeUnit.SECONDS));
              return ExecuteQueryResponse.newBuilder()
                  .setMulti(
                      MultiStatementResult.newBuilder()
                          .setParent(
                              ResultSetDescriptor.newBuilder().setQueryId("qid-parent-in-flight"))
                          .addQueryIds("qid-child-0")
                          .addQueryIds("qid-child-1")
                          .build())
                  .build();
            });
    when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(query);

    SnowflakeStatementImpl rawStmt = new SnowflakeStatementImpl(mockConnection, mockCoreApi);
    InternalResultSet lateAttachedResultSet = mock(InternalResultSet.class);
    when(lateAttachedResultSet.isClosed()).thenReturn(false);

    when(mockCoreApi.connectionGetResultSet(connHandle, "qid-child-0"))
        .thenAnswer(
            invocation -> {
              // Simulate a result set registered after close() already ran its own cleanup.
              rawStmt.openResultSets.add(lateAttachedResultSet);
              return ResultSetResponse.newBuilder()
                  .setResultSetHandle(rsHandle)
                  .setResultDescriptor(
                      ResultSetDescriptor.newBuilder()
                          .setQueryId("qid-child-0")
                          .setStatementTypeId(INSERT_TYPE_ID)
                          .setRowsAffected(9L))
                  .build();
            });

    ExecutorService executor = Executors.newSingleThreadExecutor();
    try (Statement decoratedStmt = new DecoratedSnowflakeStatementImpl(rawStmt, Telemetry.NOOP)) {
      Future<ResultSet> running =
          executor.submit(() -> decoratedStmt.executeQuery("INSERT INTO t VALUES (1); SELECT 1"));
      assertTrue(executing.await(10, TimeUnit.SECONDS));

      decoratedStmt.close();
      closed.countDown();

      ExecutionException failure =
          assertThrows(ExecutionException.class, () -> running.get(10, TimeUnit.SECONDS));
      SnowflakeSQLException sqlEx =
          assertInstanceOf(SnowflakeSQLException.class, failure.getCause());
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), sqlEx.getErrorCode());
      assertNull(sqlEx.getSQLState());
      assertEquals("Statement is closed.", sqlEx.getMessage());

      verify(lateAttachedResultSet).close();
      assertTrue(rawStmt.openResultSets.isEmpty());
      assertNull(rawStmt.currentResultSet);
      assertEquals(-1L, rawStmt.currentUpdateCount);
      assertNull(rawStmt.queryId);
      assertNull(multiStateOf(rawStmt));
    } finally {
      executor.shutdownNow();
    }
  }

  @Test
  void shouldFailPreparedAndCallableExecuteQueryWhenClosedInFlightAndReleaseStreamHandle()
      throws Exception {
    CountDownLatch psExecuting = new CountDownLatch(1);
    CountDownLatch psClosed = new CountDownLatch(1);
    @SuppressWarnings("unchecked")
    Future<ExecuteQueryResponse> psQuery = mock(Future.class);
    when(psQuery.get())
        .thenAnswer(
            invocation -> {
              psExecuting.countDown();
              assertTrue(psClosed.await(10, TimeUnit.SECONDS));
              return insertResponse(1L, "qid-ps-in-flight");
            });
    when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(psQuery);
    when(mockCoreApi.resultSetGetStream(rsHandle))
        .thenReturn(ResultSetGetStreamResponse.getDefaultInstance());

    SnowflakePreparedStatementImpl rawPs =
        new SnowflakePreparedStatementImpl(mockConnection, "SELECT 1", mockCoreApi);

    ExecutorService executor = Executors.newSingleThreadExecutor();
    try (PreparedStatement decoratedPs =
        new DecoratedSnowflakePreparedStatementImpl(rawPs, Telemetry.NOOP)) {
      Future<ResultSet> runningPs = executor.submit(() -> decoratedPs.executeQuery());
      assertTrue(psExecuting.await(10, TimeUnit.SECONDS));

      decoratedPs.close();
      psClosed.countDown();

      ExecutionException psFailure =
          assertThrows(ExecutionException.class, () -> runningPs.get(10, TimeUnit.SECONDS));
      SnowflakeSQLException psSqlEx =
          assertInstanceOf(SnowflakeSQLException.class, psFailure.getCause());
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), psSqlEx.getErrorCode());
      assertNull(psSqlEx.getSQLState());
      verify(mockCoreApi).resultSetRelease(rsHandle);
      assertNull(rawPs.queryId);
      assertEquals(-1L, rawPs.currentUpdateCount);

      CountDownLatch csExecuting = new CountDownLatch(1);
      CountDownLatch csClosed = new CountDownLatch(1);
      ResultSetHandle csRsHandle = ResultSetHandle.newBuilder().setId(101).setMagic(10100).build();
      @SuppressWarnings("unchecked")
      Future<ExecuteQueryResponse> csQuery = mock(Future.class);
      when(csQuery.get())
          .thenAnswer(
              invocation -> {
                csExecuting.countDown();
                assertTrue(csClosed.await(10, TimeUnit.SECONDS));
                return ExecuteQueryResponse.newBuilder()
                    .setSingle(
                        ResultSetResponse.newBuilder()
                            .setResultSetHandle(csRsHandle)
                            .setResultDescriptor(
                                ResultSetDescriptor.newBuilder()
                                    .setQueryId("qid-cs-in-flight")
                                    .setStatementTypeId(INSERT_TYPE_ID)
                                    .setRowsAffected(2L)))
                    .build();
              });
      when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(csQuery);
      when(mockCoreApi.resultSetGetStream(csRsHandle))
          .thenReturn(ResultSetGetStreamResponse.getDefaultInstance());

      SnowflakeCallableStatementImpl rawCs =
          new SnowflakeCallableStatementImpl(mockConnection, "{call proc_1()}", mockCoreApi);
      try (CallableStatement decoratedCs =
          new DecoratedSnowflakeCallableStatementImpl(rawCs, Telemetry.NOOP)) {
        Future<ResultSet> runningCs = executor.submit(() -> decoratedCs.executeQuery());
        assertTrue(csExecuting.await(10, TimeUnit.SECONDS));

        decoratedCs.close();
        csClosed.countDown();

        ExecutionException csFailure =
            assertThrows(ExecutionException.class, () -> runningCs.get(10, TimeUnit.SECONDS));
        SnowflakeSQLException csSqlEx =
            assertInstanceOf(SnowflakeSQLException.class, csFailure.getCause());
        assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), csSqlEx.getErrorCode());
        assertNull(csSqlEx.getSQLState());
        verify(mockCoreApi).resultSetRelease(csRsHandle);
        assertNull(rawCs.queryId);
        assertEquals(-1L, rawCs.currentUpdateCount);
      }
    } finally {
      executor.shutdownNow();
    }
  }

  @Test
  void shouldLeaveInFlightExecuteAndExecuteUpdateUntouchedWhenClosedMeanwhile() throws Exception {
    CountDownLatch updateExecuting = new CountDownLatch(1);
    CountDownLatch updateClosed = new CountDownLatch(1);
    @SuppressWarnings("unchecked")
    Future<ExecuteQueryResponse> updateQuery = mock(Future.class);
    when(updateQuery.get())
        .thenAnswer(
            invocation -> {
              updateExecuting.countDown();
              assertTrue(updateClosed.await(10, TimeUnit.SECONDS));
              return insertResponse(4L, "qid-update-in-flight");
            });
    when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(updateQuery);

    SnowflakeStatementImpl rawStmt = new SnowflakeStatementImpl(mockConnection, mockCoreApi);

    ExecutorService executor = Executors.newSingleThreadExecutor();
    try (Statement decoratedStmt = new DecoratedSnowflakeStatementImpl(rawStmt, Telemetry.NOOP)) {
      Future<Integer> runningUpdate =
          executor.submit(() -> decoratedStmt.executeUpdate("INSERT INTO t VALUES (1)"));
      assertTrue(updateExecuting.await(10, TimeUnit.SECONDS));

      decoratedStmt.close();
      updateClosed.countDown();

      assertEquals(4, runningUpdate.get(10, TimeUnit.SECONDS).intValue());
      assertTrue(decoratedStmt.isClosed());

      SQLException afterCloseEx = assertThrows(SQLException.class, decoratedStmt::getUpdateCount);
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), afterCloseEx.getErrorCode());
      assertNull(afterCloseEx.getSQLState());

      CountDownLatch execExecuting = new CountDownLatch(1);
      CountDownLatch execClosed = new CountDownLatch(1);
      @SuppressWarnings("unchecked")
      Future<ExecuteQueryResponse> execQuery = mock(Future.class);
      when(execQuery.get())
          .thenAnswer(
              invocation -> {
                execExecuting.countDown();
                assertTrue(execClosed.await(10, TimeUnit.SECONDS));
                return insertResponse(2L, "qid-exec-in-flight");
              });
      when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(execQuery);

      try (Statement decoratedExecStmt =
          new DecoratedSnowflakeStatementImpl(
              new SnowflakeStatementImpl(mockConnection, mockCoreApi), Telemetry.NOOP)) {
        Future<Boolean> runningExec =
            executor.submit(
                () -> Boolean.valueOf(decoratedExecStmt.execute("INSERT INTO t VALUES (1)")));
        assertTrue(execExecuting.await(10, TimeUnit.SECONDS));

        decoratedExecStmt.close();
        execClosed.countDown();

        assertFalse(runningExec.get(10, TimeUnit.SECONDS).booleanValue());
        assertTrue(decoratedExecStmt.isClosed());

        SQLException afterExecCloseEx =
            assertThrows(SQLException.class, decoratedExecStmt::getResultSet);
        assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), afterExecCloseEx.getErrorCode());
        assertNull(afterExecCloseEx.getSQLState());
      }
    } finally {
      executor.shutdownNow();
    }
  }

  @Test
  void shouldReturnTrueFromCoreLoggingBridgeFlushLogsWhenNativeLibraryIsNotLoaded()
      throws Exception {
    assertEquals(5_000L, CoreLoggingBridge.DEFAULT_FLUSH_TIMEOUT_MS);

    Field loadedField = NativeLibraryLoader.class.getDeclaredField("loaded");
    Field failureField = NativeLibraryLoader.class.getDeclaredField("loadFailure");
    loadedField.setAccessible(true);
    failureField.setAccessible(true);

    boolean savedLoaded = loadedField.getBoolean(null);
    Object savedFailure = failureField.get(null);
    try {
      loadedField.setBoolean(null, false);
      failureField.set(
          null,
          new SFSQLException(ErrorCode.NATIVE_LIBRARY_LOAD_FAILED, "simulated native load error"));

      assertTrue(CoreLoggingBridge.flushLogs());
      assertTrue(CoreLoggingBridge.flushLogs(0L));
      assertTrue(CoreLoggingBridge.flushLogs(250L));
      assertTrue(CoreLoggingBridge.flushLogs(-1L));
      assertTrue(CoreLoggingBridge.flushLogs(Long.MIN_VALUE));
    } finally {
      failureField.set(null, savedFailure);
      loadedField.setBoolean(null, savedLoaded);
    }
  }

  private ExecuteQueryResponse insertResponse(long rowsAffected, String queryId) {
    return ExecuteQueryResponse.newBuilder()
        .setSingle(
            ResultSetResponse.newBuilder()
                .setResultSetHandle(rsHandle)
                .setResultDescriptor(
                    ResultSetDescriptor.newBuilder()
                        .setQueryId(queryId)
                        .setStatementTypeId(INSERT_TYPE_ID)
                        .setRowsAffected(rowsAffected)))
        .build();
  }

  @SuppressWarnings("unchecked")
  private static Map<Integer, ParameterValue> parameterMap(SnowflakePreparedStatementImpl ps)
      throws Exception {
    Field field = SnowflakePreparedStatementImpl.class.getDeclaredField("parameterValues");
    field.setAccessible(true);
    return (Map<Integer, ParameterValue>) field.get(ps);
  }

  private static PreparedBatch preparedBatch(SnowflakePreparedStatementImpl ps) throws Exception {
    Field field = SnowflakePreparedStatementImpl.class.getDeclaredField("batch");
    field.setAccessible(true);
    return (PreparedBatch) field.get(ps);
  }

  @SuppressWarnings("unchecked")
  private static Map<Integer, ParameterValue> batchColumns(PreparedBatch batch) throws Exception {
    Field field = PreparedBatch.class.getDeclaredField("columns");
    field.setAccessible(true);
    return (Map<Integer, ParameterValue>) field.get(batch);
  }

  private static Object multiStateOf(SnowflakeStatementImpl stmt) throws Exception {
    Field field = SnowflakeStatementImpl.class.getDeclaredField("multiState");
    field.setAccessible(true);
    return field.get(stmt);
  }
}
