package net.snowflake.client.internal.api.implementation.statement;

import static java.util.concurrent.CompletableFuture.completedFuture;
import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.anyInt;
import static org.mockito.ArgumentMatchers.anyLong;
import static org.mockito.ArgumentMatchers.anyString;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.ArgumentMatchers.notNull;
import static org.mockito.Mockito.doReturn;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.spy;
import static org.mockito.Mockito.times;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import java.lang.reflect.Field;
import java.math.BigInteger;
import java.net.InetAddress;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.sql.BatchUpdateException;
import java.sql.Clob;
import java.sql.PreparedStatement;
import java.sql.SQLException;
import java.sql.SQLFeatureNotSupportedException;
import java.sql.Statement;
import java.sql.Timestamp;
import java.sql.Types;
import java.time.Instant;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicReference;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.exception.SnowflakeSQLException;
import net.snowflake.client.internal.api.decorator.Telemetry;
import net.snowflake.client.internal.api.implementation.connection.InternalSnowflakeConnection;
import net.snowflake.client.internal.api.implementation.connection.SnowflakeClob;
import net.snowflake.client.internal.api.implementation.exception.CoreException;
import net.snowflake.client.internal.api.implementation.parameters.FrozenParametersRegistry;
import net.snowflake.client.internal.api.implementation.parameters.Parameter;
import net.snowflake.client.internal.api.implementation.parameters.ParametersRegistry;
import net.snowflake.client.internal.unicore.ConfigSettingFactory;
import net.snowflake.client.internal.unicore.CoreDriverApi;
import net.snowflake.client.internal.unicore.NativeBuffer;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.BinaryDataPtr;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ConfigSetting;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ConnectionHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.DriverException;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ErrorKind;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ExecuteQueryResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.PrepareResult;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.QueryBindings;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetDescriptor;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementNewResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementPrepareResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementReleaseResponse;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.mockito.ArgumentCaptor;

public class SnowflakePreparedStatementImplTest {
  private static final BigInteger LARGE_BIG_INTEGER =
      new BigInteger("123456789012345678901234567890");

  private static final long INSERT_TYPE_ID = 0x3000L + 0x100L;

  private final ConnectionHandle connHandle =
      ConnectionHandle.newBuilder().setId(1).setMagic(100).build();
  private final StatementHandle stmtHandle =
      StatementHandle.newBuilder().setId(10).setMagic(1000).build();

  private CoreDriverApi mockCoreApi;
  private InternalSnowflakeConnection mockConnection;

  @BeforeEach
  void setUp() throws Exception {
    mockCoreApi = mock(CoreDriverApi.class);
    mockConnection = mock(InternalSnowflakeConnection.class);
    when(mockConnection.getHandle()).thenReturn(connHandle);
    // Default parameters expose CLIENT_STAGE_ARRAY_BINDING_THRESHOLD=65280, so the small batches
    // here stay well below it and the stage-bind decision short-circuits onto the JSON path.
    when(mockConnection.getParameters()).thenReturn(ParametersRegistry.EMPTY);
    when(mockCoreApi.statementNew(any()))
        .thenReturn(StatementNewResponse.newBuilder().setStmtHandle(stmtHandle).build());
    when(mockCoreApi.statementRelease(any()))
        .thenReturn(StatementReleaseResponse.getDefaultInstance());
    when(mockCoreApi.statementPrepare(any())).thenReturn(prepareResponse(true));
  }

  private SnowflakePreparedStatementImpl createPreparedStatement(String sql) {
    return new SnowflakePreparedStatementImpl(mockConnection, sql, mockCoreApi);
  }

  /**
   * The public-contract view: the generated decorator wrapping the raw impl. It translates the
   * runtime carriers the impl throws into the checked {@link java.sql.SQLException} types the JDBC
   * API promises, so tests asserting the public exception contract must go through this.
   */
  private PreparedStatement createDecoratedPreparedStatement(String sql) {
    return new DecoratedSnowflakePreparedStatementImpl(
        createPreparedStatement(sql), Telemetry.NOOP);
  }

  @Test
  void shouldRetryArrayBindBatchWithInlineJsonWhenStageBindingIsDisabled() throws Exception {
    forceStageArrayBindingThreshold(1L);

    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenThrow(new CoreException(stageBindingDisabledError(), null))
        .thenReturn(completedFuture(insertResponse(1L)));

    ps.setInt(1, 42);
    ps.addBatch();

    assertArrayEquals(new int[] {1}, ps.executeBatch());

    ArgumentCaptor<QueryBindings> bindingsCaptor = ArgumentCaptor.forClass(QueryBindings.class);
    verify(mockCoreApi, times(2)).statementExecuteQuery(any(), bindingsCaptor.capture(), eq(0));
    List<QueryBindings> attempts = bindingsCaptor.getAllValues();
    assertTrue(attempts.get(0).hasCsv(), "first attempt must use stage (CSV) bindings");
    assertFalse(attempts.get(0).hasJson());
    assertTrue(attempts.get(1).hasJson(), "retry must fall back to inline JSON bindings");
    assertFalse(attempts.get(1).hasCsv());
  }

  @Test
  void shouldNotRetryWhenStageBindingFailsOnTheInlineJsonPath() throws Exception {
    PreparedStatement ps = createDecoratedPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenThrow(new CoreException(stageBindingDisabledError(), null));

    ps.setInt(1, 1);
    ps.addBatch();

    BatchUpdateException ex = assertThrows(BatchUpdateException.class, ps::executeBatch);
    assertEquals(Statement.EXECUTE_FAILED, ex.getUpdateCounts()[0]);
    verify(mockCoreApi, times(1)).statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
  }

  @Test
  void shouldNotRetryNonStageBindingFailuresOnTheStageBindPath() throws Exception {
    forceStageArrayBindingThreshold(1L);

    PreparedStatement ps = createDecoratedPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenThrow(driverExceptionWithVendorCode(7));

    ps.setInt(1, 1);
    ps.addBatch();

    BatchUpdateException ex = assertThrows(BatchUpdateException.class, ps::executeBatch);
    assertEquals(7, ex.getErrorCode());
    assertEquals(Statement.EXECUTE_FAILED, ex.getUpdateCounts()[0]);
    verify(mockCoreApi, times(1)).statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
  }

  @Test
  void executeBatchSendsSingleQueryAndExpandsAggregateUpdateCount() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(3L)));

    ps.setInt(1, 1);
    ps.addBatch();
    ps.setInt(1, 2);
    ps.addBatch();
    ps.setInt(1, 3);
    ps.addBatch();

    int[] counts = ps.executeBatch();

    assertArrayEquals(new int[] {1, 1, 1}, counts);
    verify(mockCoreApi, times(1)).statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
  }

  @Test
  void executeBatchReturnsSuccessNoInfoWhenServerCountDiffersFromBatchSize() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(7L)));

    ps.setInt(1, 1);
    ps.addBatch();
    ps.setInt(1, 2);
    ps.addBatch();

    int[] counts = ps.executeBatch();
    assertArrayEquals(
        new int[] {Statement.SUCCESS_NO_INFO, Statement.SUCCESS_NO_INFO},
        counts,
        "non-matching aggregate must fan out to one SUCCESS_NO_INFO per batch row");
  }

  @Test
  void shouldExecuteNonInsertBatchOneRowAtATimeWithOrderedUpdateCounts() throws Exception {
    SnowflakePreparedStatementImpl ps =
        createPreparedStatement("UPDATE t SET value = ? WHERE id = ?");
    when(mockCoreApi.statementPrepare(any())).thenReturn(prepareResponse(false));
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L, "qid-update-1")))
        .thenReturn(completedFuture(insertResponse(2L, "qid-update-2")))
        .thenReturn(completedFuture(insertResponse(3L, "qid-update-3")));

    for (int row = 1; row <= 3; row++) {
      ps.setInt(1, row * 10);
      ps.setInt(2, row);
      ps.addBatch();
    }

    assertArrayEquals(new int[] {1, 2, 3}, ps.executeBatch());
    verify(mockCoreApi, times(3)).statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
    assertArrayEquals(
        new String[] {"qid-update-1", "qid-update-2", "qid-update-3"},
        ps.getBatchQueryIDs().toArray(new String[0]));
  }

  @Test
  void shouldContinueNonInsertBatchAfterFailureAndPreservePerRowResults() throws Exception {
    SnowflakePreparedStatementImpl impl =
        createPreparedStatement("UPDATE t SET value = ? WHERE id = ?");
    PreparedStatement ps = new DecoratedSnowflakePreparedStatementImpl(impl, Telemetry.NOOP);
    when(mockCoreApi.statementPrepare(any())).thenReturn(prepareResponse(false));
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L, "qid-update-1")))
        .thenThrow(
            new CoreException(
                DriverException.newBuilder()
                    .setMessage("row failed")
                    .setSqlState("42000")
                    .setVendorCode(7)
                    .build(),
                null))
        .thenReturn(completedFuture(insertResponse(3L, "qid-update-3")));

    for (int row = 1; row <= 3; row++) {
      ps.setInt(1, row * 10);
      ps.setInt(2, row);
      ps.addBatch();
    }

    BatchUpdateException ex = assertThrows(BatchUpdateException.class, ps::executeBatch);
    assertArrayEquals(new int[] {1, Statement.EXECUTE_FAILED, 3}, ex.getUpdateCounts());
    assertEquals("42000", ex.getSQLState());
    assertEquals(7, ex.getErrorCode());
    verify(mockCoreApi, times(3)).statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
    assertArrayEquals(
        new String[] {"qid-update-1", null, "qid-update-3"},
        impl.getBatchQueryIDs().toArray(new String[0]));
    assertEquals(0, ps.executeBatch().length, "batch is cleared after per-row execution");
  }

  @Test
  void shouldMapNoUpdateCountToSuccessNoInfoOnNonInsertExecuteLargeBatch() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("UPDATE t SET value = ? WHERE id = ?"))) {
      when(mockCoreApi.statementPrepare(any())).thenReturn(prepareResponse(false));
      long largeCount = (long) Integer.MAX_VALUE + 1L;
      doReturn(StatementTypeClassifier.NO_UPDATE_COUNT, largeCount)
          .when(ps)
          .executeLargeUpdateWithBindings(anyString(), any());

      ps.setInt(1, 10);
      ps.setInt(2, 1);
      ps.addBatch();
      ps.setInt(1, 20);
      ps.setInt(2, 2);
      ps.addBatch();

      assertArrayEquals(
          new long[] {Statement.SUCCESS_NO_INFO, largeCount},
          ps.executeLargeBatch(),
          "NO_UPDATE_COUNT maps to SUCCESS_NO_INFO; out-of-int counts stay as longs");
    }
  }

  @Test
  void executeBatchOnEmptyBatchReturnsEmptyArrayAndSkipsRpc() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");

    int[] counts = ps.executeBatch();
    assertEquals(0, counts.length);
    verify(mockCoreApi, times(0)).statementExecuteQuery(any(), any(), anyInt());
  }

  @Test
  void executeLargeBatchReturnsLongCountsExpandedFromAggregate() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(2L)));

    ps.setInt(1, 1);
    ps.addBatch();
    ps.setInt(1, 2);
    ps.addBatch();

    long[] counts = ps.executeLargeBatch();
    assertEquals(2, counts.length);
    assertEquals(1L, counts[0]);
    assertEquals(1L, counts[1]);
  }

  @Test
  void shouldRejectAddBatchWithSqlOnPreparedStatement() {
    PreparedStatement ps = createDecoratedPreparedStatement("INSERT INTO t VALUES (?)");
    SnowflakeSQLException thrown =
        assertThrows(SnowflakeSQLException.class, () -> ps.addBatch("INSERT INTO t VALUES (1)"));
    assertEquals(200042, thrown.getErrorCode());
    assertEquals("0A000", thrown.getSQLState());
    assertEquals(
        "Statement 'INSERT INTO t VALUES...' cannot be executed using current API.",
        thrown.getMessage());
  }

  @Test
  void shouldRejectExecuteWithSqlOnPreparedStatement() {
    PreparedStatement ps = createDecoratedPreparedStatement("SELECT ?");

    for (ThrowingCall call :
        new ThrowingCall[] {
          () -> ps.execute("SELECT 1"), () -> ps.executeUpdate("UPDATE t SET c = 1"),
        }) {
      SnowflakeSQLException thrown = assertThrows(SnowflakeSQLException.class, call::run);
      assertEquals(200042, thrown.getErrorCode());
      assertEquals("0A000", thrown.getSQLState());
      assertTrue(thrown.getMessage().endsWith("cannot be executed using current API."));
    }
    verify(mockCoreApi, never()).statementExecuteQuery(any(), any(), anyInt());
  }

  @Test
  void shouldRejectNullSqlOnPreparedStatementWithSqlException() {
    PreparedStatement ps = createDecoratedPreparedStatement("SELECT ?");

    for (ThrowingCall call :
        new ThrowingCall[] {
          () -> ps.addBatch(null), () -> ps.execute(null), () -> ps.executeUpdate(null),
        }) {
      SnowflakeSQLException thrown = assertThrows(SnowflakeSQLException.class, call::run);
      assertEquals(200042, thrown.getErrorCode());
      assertEquals("Statement 'null' cannot be executed using current API.", thrown.getMessage());
    }
  }

  @Test
  void shouldRejectExecuteWithSqlAndGeneratedKeysOnPreparedStatement() throws Exception {
    PreparedStatement ps = createDecoratedPreparedStatement("SELECT ?");

    for (ThrowingCall call :
        new ThrowingCall[] {
          () -> ps.execute("SELECT 1", Statement.NO_GENERATED_KEYS),
          () -> ps.execute("SELECT 1", new int[] {1}),
          () -> ps.execute("SELECT 1", new String[] {"c"}),
          () -> ps.executeUpdate("UPDATE t SET c = 1", Statement.NO_GENERATED_KEYS),
          () -> ps.executeUpdate("UPDATE t SET c = 1", new int[] {1}),
          () -> ps.executeUpdate("UPDATE t SET c = 1", new String[] {"c"}),
        }) {
      assertThrows(SQLFeatureNotSupportedException.class, call::run);
    }
    verify(mockCoreApi, never()).statementExecuteQuery(any(), any(), anyInt());
  }

  @Test
  void shouldRejectSetObjectOfUnsupportedType() {
    PreparedStatement ps = createDecoratedPreparedStatement("SELECT ?");

    SnowflakeSQLException thrown =
        assertThrows(SnowflakeSQLException.class, () -> ps.setObject(1, new Object()));

    assertEquals(ErrorCode.DATA_TYPE_NOT_SUPPORTED.getMessageCode(), thrown.getErrorCode());
    assertEquals(ErrorCode.DATA_TYPE_NOT_SUPPORTED.getSqlState(), thrown.getSQLState());
    assertEquals(
        "Data type not supported for binding: Object type: class java.lang.Object.",
        thrown.getMessage());
  }

  @FunctionalInterface
  private interface ThrowingCall {
    void run() throws SQLException;
  }

  @Test
  void shouldWrapExecuteBatchFailureAsBatchUpdateExceptionWithExecuteFailedSlots()
      throws Exception {
    // Route through the decorator so executeBatch surfaces the checked BatchUpdateException. The
    // failure is seeded as a CoreException — what the real CoreDriverApi facade produces and the
    // only type the batch path catches.
    PreparedStatement ps = createDecoratedPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenThrow(
            new CoreException(
                DriverException.newBuilder()
                    .setMessage("boom")
                    .setSqlState("42000")
                    .setVendorCode(7)
                    .build(),
                null));

    ps.setInt(1, 1);
    ps.addBatch();
    ps.setInt(1, 2);
    ps.addBatch();
    ps.setInt(1, 3);
    ps.addBatch();

    BatchUpdateException ex = assertThrows(BatchUpdateException.class, ps::executeBatch);
    assertArrayEquals(
        new int[] {Statement.EXECUTE_FAILED, Statement.EXECUTE_FAILED, Statement.EXECUTE_FAILED},
        ex.getUpdateCounts());
    assertEquals("42000", ex.getSQLState());
    assertEquals(7, ex.getErrorCode());

    int[] second = ps.executeBatch();
    assertEquals(0, second.length, "batch is cleared even after a failed executeBatch");
  }

  @Test
  void executeBatchPopulatesAndResetsBatchQueryIds() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L)));

    ps.setInt(1, 1);
    ps.addBatch();
    ps.executeBatch();
    assertEquals(1, ps.getBatchQueryIDs().size(), "PS array-bind batch is a single round-trip");

    ps.setInt(1, 2);
    ps.addBatch();
    ps.executeBatch();
    assertEquals(
        1,
        ps.getBatchQueryIDs().size(),
        "second executeBatch resets and re-populates rather than appending");
  }

  @Test
  void getQueryIdReflectsLastSuccessfulExecuteQuery() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L, "qid-prepared")));

    ps.setInt(1, 1);
    ps.executeUpdate();

    assertEquals("qid-prepared", ps.getQueryID());
  }

  @Test
  void shouldReturnRowsAffectedFromPreparedExecuteLargeUpdate() throws Exception {
    long overflowCount = (long) Integer.MAX_VALUE + 5L;
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L, "qid-prepared")))
        .thenReturn(completedFuture(insertResponse(overflowCount, "qid-overflow")));

    try (PreparedStatement decorated =
        createDecoratedPreparedStatement("INSERT INTO t VALUES (?)")) {
      decorated.setInt(1, 1);
      assertEquals(1L, decorated.executeLargeUpdate());
      assertEquals(1L, decorated.getLargeUpdateCount());
      assertEquals(1, decorated.getUpdateCount());
      assertNull(decorated.getResultSet());

      decorated.setInt(1, 2);
      assertEquals(overflowCount, decorated.executeLargeUpdate());
      assertEquals(overflowCount, decorated.getLargeUpdateCount());
      SnowflakeSQLException countEx =
          assertInstanceOf(
              SnowflakeSQLException.class,
              assertThrows(SQLException.class, decorated::getUpdateCount));
      assertEquals("Update count exceeds JDBC int range", countEx.getMessage());
      assertEquals("qid-overflow", countEx.getQueryId());
      assertInstanceOf(ArithmeticException.class, countEx.getCause());
    }
  }

  @Test
  void shouldRejectPreparedExecuteLargeUpdateWhenStatementProducesResultSet() throws Exception {
    SnowflakePreparedStatementImpl raw =
        new SnowflakePreparedStatementImpl(mockConnection, "SELECT ?", mockCoreApi) {
          @Override
          boolean executeWithBindings(
              String sql,
              PreparedStatementBindingSerializer.NativeBindings bindings,
              CallingMethod caller) {
            assertEquals(CallingMethod.EXECUTE_UPDATE, caller);
            this.queryId = "qid-select";
            return true;
          }
        };

    try (PreparedStatement decorated =
        new DecoratedSnowflakePreparedStatementImpl(raw, Telemetry.NOOP)) {
      decorated.setInt(1, 1);
      SnowflakeSQLException largeUpdateEx =
          assertInstanceOf(
              SnowflakeSQLException.class,
              assertThrows(SQLException.class, decorated::executeLargeUpdate));
      assertEquals(
          "Statement 'SELECT ?' cannot be executed using current API.", largeUpdateEx.getMessage());
      assertEquals("qid-select", largeUpdateEx.getQueryId());
      assertEquals("0A000", largeUpdateEx.getSQLState());
      assertEquals(200042, largeUpdateEx.getErrorCode());
    }
  }

  @Test
  void shouldPreserveQueryIdFromFailedPreparedExecuteWhenServerProvidesIt() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)");
    // The failure is a CoreException — the type the real CoreDriverApi facade surfaces (it wraps
    // the transport-layer ServiceException, preserving the server-side query id) and the type the
    // impl's execute path catches to capture that id.
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenReturn(completedFuture(insertResponse(1L, "qid-prior")))
        .thenThrow(driverExceptionWithQueryId("qid-prepared-failed"));

    ps.setInt(1, 1);
    ps.executeUpdate();
    assertEquals("qid-prior", ps.getQueryID());

    ps.setInt(1, 2);
    assertThrows(CoreException.class, ps::executeUpdate);
    assertEquals(
        "qid-prepared-failed",
        ps.getQueryID(),
        "Failed prepared execute should overwrite the prior id with the server-side one");
  }

  @Test
  void shouldFallBackToEmptyMetadataOnIgnoredDescribeErrorAndCacheResult() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("CREATE TABLE t (id INT)");
    // Error code 7 (statement cannot be prepared) is ignored in describe mode.
    when(mockCoreApi.statementPrepare(any())).thenThrow(driverExceptionWithVendorCode(7));

    assertEquals(0, ps.getParameterMetaData().getParameterCount());
    // Second call must reuse the cached empty metadata rather than re-issuing describe.
    assertEquals(0, ps.getParameterMetaData().getParameterCount());
    verify(mockCoreApi, times(1)).statementPrepare(any());
  }

  @Test
  void getParameterMetaDataPropagatesNonIgnoredDescribeError() throws Exception {
    SnowflakePreparedStatementImpl ps = createPreparedStatement("SELECT ?");
    when(mockCoreApi.statementPrepare(any())).thenThrow(driverExceptionWithVendorCode(1003));

    // The raw impl rethrows a non-ignored describe error untranslated as CoreException; the
    // decorator would map it to a SnowflakeSQLException at the public boundary.
    assertThrows(CoreException.class, ps::getParameterMetaData);
  }

  @Test
  void shouldBindNullClobViaSetNull() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("INSERT INTO t VALUES (?)"))) {
      ps.setClob(1, (Clob) null);

      verify(ps).setNull(1, Types.CLOB);
      verify(ps, never()).setString(anyInt(), anyString());
    }
  }

  @Test
  void shouldBindEmptyStringWhenClobLengthIsZeroWithoutCallingGetSubString() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("INSERT INTO t VALUES (?)"))) {
      Clob emptyClob = mock(Clob.class);
      when(emptyClob.length()).thenReturn(0L);

      ps.setClob(1, emptyClob);

      verify(emptyClob, never()).getSubString(anyLong(), anyInt());
      verify(ps).setString(1, "");
    }
  }

  @Test
  void shouldRejectClobWhoseLengthExceedsMaxValue() throws Exception {
    try (PreparedStatement ps = createDecoratedPreparedStatement("INSERT INTO t VALUES (?)")) {
      Clob oversizedClob = mock(Clob.class);
      when(oversizedClob.length()).thenReturn((long) Integer.MAX_VALUE + 1L);

      SQLException ex = assertThrows(SQLException.class, () -> ps.setClob(1, oversizedClob));

      assertTrue(
          ex.getMessage().contains("exceeds the maximum supported size"),
          "Expected oversize CLOB error message");
      verify(oversizedClob, never()).getSubString(anyLong(), anyInt());
    }
  }

  @Test
  void shouldBindNonEmptyClobViaGetSubString() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("INSERT INTO t VALUES (?)"))) {
      Clob clob = mock(Clob.class);
      when(clob.length()).thenReturn(5L);
      when(clob.getSubString(1, 5)).thenReturn("hello");

      ps.setClob(1, clob);

      verify(clob).getSubString(1, 5);
      verify(ps).setString(1, "hello");
    }
  }

  @Test
  void shouldBindTypedInetAddressAsHostAddressText() throws Exception {
    InetAddress value = InetAddress.getByAddress(new byte[] {(byte) 192, (byte) 168, 0, 1});
    try (SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)")) {
      ps.setObject(1, value, Types.VARCHAR);
      assertEquals("192.168.0.1", boundParameterValue(ps, 1));
      ps.setObject(1, value, Types.VARCHAR, 0);
      assertEquals("192.168.0.1", boundParameterValue(ps, 1));
    }
  }

  private static String boundParameterValue(SnowflakePreparedStatementImpl ps, int index)
      throws Exception {
    Field field = SnowflakePreparedStatementImpl.class.getDeclaredField("parameterValues");
    field.setAccessible(true);
    @SuppressWarnings("unchecked")
    Map<Integer, PreparedStatementBindingSerializer.ParameterValue> values =
        (Map<Integer, PreparedStatementBindingSerializer.ParameterValue>) field.get(ps);
    return (String) values.get(index).value();
  }

  @Test
  void shouldBindInetAddressAsHostAddressText() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("INSERT INTO t VALUES (?, ?)"))) {
      ps.setObject(1, InetAddress.getByName("192.168.0.1"));
      ps.setObject(2, InetAddress.getByName("2001:db8::1"));

      verify(ps).setString(1, "192.168.0.1");
      verify(ps).setString(2, "2001:db8:0:0:0:0:0:1");
    }
  }

  @Test
  void shouldBindBareTimestampWhenSessionMappingUsesLowercaseWireName() throws Exception {
    assertBareTimestampBindType("timestamp_ntz", "TIMESTAMP_NTZ");
  }

  @Test
  void shouldBindBareTimestampAsLtzWhenSessionMappingUsesLowercaseWireName() throws Exception {
    assertBareTimestampBindType("timestamp_ltz", "TIMESTAMP_LTZ");
  }

  @Test
  void shouldBindBareTimestampAsTzWhenSessionMappingUsesLowercaseWireName() throws Exception {
    assertBareTimestampBindType("timestamp_tz", "TIMESTAMP_TZ");
  }

  @Test
  void shouldReportConnectionClosedWhenConnectionIsClosedButPreparedStatementStaysOpen()
      throws Exception {
    when(mockConnection.isClosed()).thenReturn(true);
    PreparedStatement ps = createDecoratedPreparedStatement("SELECT ?");
    assertFalse(ps.isClosed());

    SQLException ex = assertThrows(SQLException.class, () -> ps.executeQuery());

    assertEquals("Connection has been closed.", ex.getMessage());
    assertEquals(ErrorCode.CONNECTION_CLOSED.getSqlState(), ex.getSQLState());
    assertEquals(ErrorCode.CONNECTION_CLOSED.getMessageCode(), ex.getErrorCode());
  }

  @Test
  void shouldDefaultBareTimestampToLtzWhenSessionMappingIsUnrecognized() throws Exception {
    assertBareTimestampBindType("timestamp_unknown", "TIMESTAMP_LTZ");
  }

  @Test
  void shouldInvokeStatementExecuteQueryWhenClobIsBound() throws Exception {
    try (SnowflakePreparedStatementImpl ps =
        spy(createPreparedStatement("INSERT INTO t VALUES (?)"))) {
      when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
          .thenReturn(completedFuture(insertResponse(1L)));
      Clob clob = new SnowflakeClob("pooling clob");

      ps.setClob(1, clob);
      ps.executeUpdate();

      verify(ps).setString(1, "pooling clob");
      verify(mockCoreApi, times(1))
          .statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0));
    }
  }

  private void forceStageArrayBindingThreshold(long threshold) {
    Map<String, ConfigSetting> parameters =
        Collections.singletonMap(
            Parameter.CLIENT_STAGE_ARRAY_BINDING_THRESHOLD.getKey(),
            ConfigSettingFactory.from(threshold));
    when(mockConnection.getParameters()).thenReturn(new FrozenParametersRegistry(parameters));
  }

  @Test
  void shouldBindBigIntegerFromSetBigIntegerAsFixedDecimalString() throws Exception {
    String json = bindingJson(ps -> ps.setBigInteger(1, LARGE_BIG_INTEGER));

    assertTrue(json.contains("\"type\":\"FIXED\""), json);
    assertTrue(json.contains("\"value\":\"" + LARGE_BIG_INTEGER + "\""), json);
  }

  @Test
  void shouldBindBigIntegerFromSetObjectAsFixedDecimalString() throws Exception {
    String json = bindingJson(ps -> ps.setObject(1, LARGE_BIG_INTEGER.negate()));

    assertTrue(json.contains("\"type\":\"FIXED\""), json);
    assertTrue(json.contains("\"value\":\"-" + LARGE_BIG_INTEGER + "\""), json);
  }

  @Test
  void shouldBindNullBigIntegerAsSqlNull() throws Exception {
    String json = bindingJson(ps -> ps.setBigInteger(1, null));

    assertFalse(json.contains("\"null\""), json);
  }

  private interface Binder {
    void bind(SnowflakePreparedStatementImpl ps) throws Exception;
  }

  private String bindingJson(Binder binder) throws Exception {
    AtomicReference<String> json = new AtomicReference<>();
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenAnswer(
            invocation -> {
              json.set(utf8Json(invocation.getArgument(1)));
              return completedFuture(insertResponse(1L));
            });
    try (SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)")) {
      binder.bind(ps);
      assertEquals(1, ps.executeUpdate());
    }
    return json.get();
  }

  private void assertBareTimestampBindType(String mapping, String expectedType) throws Exception {
    forceClientTimestampTypeMapping(mapping);
    AtomicReference<String> json = new AtomicReference<>();
    when(mockCoreApi.statementExecuteQuery(any(), notNull(QueryBindings.class), eq(0)))
        .thenAnswer(
            invocation -> {
              json.set(utf8Json(invocation.getArgument(1)));
              return completedFuture(insertResponse(1L));
            });

    try (SnowflakePreparedStatementImpl ps = createPreparedStatement("INSERT INTO t VALUES (?)")) {
      ps.setTimestamp(1, Timestamp.from(Instant.parse("2024-01-15T12:34:56Z")));
      assertEquals(1, ps.executeUpdate());
    }

    assertTrue(
        json.get().contains("\"type\":\"" + expectedType + "\""),
        "bind JSON should declare " + expectedType + " but was " + json.get());
  }

  private static String utf8Json(QueryBindings bindings) {
    BinaryDataPtr json = bindings.getJson();
    long address =
        ByteBuffer.wrap(json.getValue().toByteArray()).order(ByteOrder.LITTLE_ENDIAN).getLong();
    ByteBuffer bytes = NativeBuffer.view(address, (int) json.getLength());
    byte[] copy = new byte[bytes.remaining()];
    bytes.get(copy);
    return new String(copy, StandardCharsets.UTF_8);
  }

  private void forceClientTimestampTypeMapping(String mapping) {
    Map<String, ConfigSetting> parameters =
        Collections.singletonMap(
            Parameter.CLIENT_TIMESTAMP_TYPE_MAPPING.getKey(), ConfigSettingFactory.from(mapping));
    when(mockConnection.getParameters()).thenReturn(new FrozenParametersRegistry(parameters));
  }

  private static DriverException stageBindingDisabledError() {
    return DriverException.newBuilder()
        .setMessage("SYSTEM$BIND stage is disabled")
        .setKind(ErrorKind.ERROR_KIND_STAGE_BINDING)
        .build();
  }

  private static CoreException driverExceptionWithVendorCode(int vendorCode) {
    DriverException error =
        DriverException.newBuilder()
            .setMessage("describe failure")
            .setVendorCode(vendorCode)
            .build();
    return new CoreException(error, null);
  }

  private static CoreException driverExceptionWithQueryId(String queryId) {
    DriverException error =
        DriverException.newBuilder().setMessage("server-side failure").setQueryId(queryId).build();
    return new CoreException(error, null);
  }

  private static StatementPrepareResponse prepareResponse(boolean arrayBindSupported) {
    return StatementPrepareResponse.newBuilder()
        .setResult(PrepareResult.newBuilder().setArrayBindSupported(arrayBindSupported).build())
        .build();
  }

  private static ExecuteQueryResponse insertResponse(long rowsAffected) {
    return insertResponse(rowsAffected, "qid");
  }

  private static ExecuteQueryResponse insertResponse(long rowsAffected, String queryId) {
    ResultSetDescriptor descriptor =
        ResultSetDescriptor.newBuilder()
            .setQueryId(queryId)
            .setStatementTypeId(INSERT_TYPE_ID)
            .setRowsAffected(rowsAffected)
            .build();
    ResultSetResponse single =
        ResultSetResponse.newBuilder().setResultDescriptor(descriptor).build();
    return ExecuteQueryResponse.newBuilder().setSingle(single).build();
  }
}
