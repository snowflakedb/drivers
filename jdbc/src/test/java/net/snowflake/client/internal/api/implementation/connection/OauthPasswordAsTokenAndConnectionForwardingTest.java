package net.snowflake.client.internal.api.implementation.connection;

import static net.snowflake.jdbc.utils.JsonTestUtils.objectNode;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.ArgumentMatchers.isNull;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import com.fasterxml.jackson.databind.node.ObjectNode;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.sql.Connection;
import java.sql.ResultSet;
import java.sql.Statement;
import java.util.Base64;
import java.util.Map;
import java.util.Properties;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.stream.Stream;
import java.util.zip.GZIPOutputStream;
import net.snowflake.client.api.datasource.SnowflakeDataSource;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.exception.SnowflakeSQLException;
import net.snowflake.client.internal.api.implementation.datasource.SnowflakeBasicDataSource;
import net.snowflake.client.internal.api.implementation.parameters.OauthPasswordAsToken;
import net.snowflake.client.internal.unicore.CoreDriverApi;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ConfigSetting;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ExecuteQueryResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetDescriptor;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetGetStreamResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetReleaseResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ResultSetResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementHandle;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementNewResponse;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.StatementReleaseResponse;
import net.snowflake.jdbc.wiremock.WiremockClient;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;
import org.junit.jupiter.params.provider.ValueSource;
import org.mockito.ArgumentCaptor;

class OauthPasswordAsTokenAndConnectionForwardingTest {

  @ParameterizedTest
  @ValueSource(strings = {"", " ", "   ", "\t\n"})
  void shouldPromotePasswordToTokenWhenTokenFilePathIsBlankAcrossCasings(String blankPath) {
    Properties input = new Properties();
    input.setProperty("Authenticator", "oauth");
    input.setProperty("PASSWORD", "pool-rotated-token");
    input.setProperty("TOKEN_FILE_PATH", blankPath);
    input.setProperty("token_file_path", "");

    Properties resolved = OauthPasswordAsToken.apply(input);

    assertEquals("pool-rotated-token", resolved.getProperty("token"));
    assertNull(resolved.getProperty("password"));
    assertFalse(resolved.containsKey("PASSWORD"));
    assertEquals("pool-rotated-token", input.getProperty("PASSWORD"));
  }

  @Test
  void shouldKeepExplicitTokenFilePathWhenAnyCasingOfTokenFilePathIsNonBlank() {
    Properties mixedCase = new Properties();
    mixedCase.setProperty("authenticator", "OAUTH");
    mixedCase.setProperty("password", "pool-rotated-token");
    mixedCase.setProperty("token_file_path", "   ");
    mixedCase.setProperty("TOKEN_FILE_PATH", "/var/run/secrets/snowflake/token");

    assertSame(mixedCase, OauthPasswordAsToken.apply(mixedCase));

    Properties camelCase = new Properties();
    camelCase.setProperty("authenticator", "OAUTH");
    camelCase.setProperty("password", "pool-rotated-token");
    camelCase.setProperty("Token_File_Path", "/tmp/oauth-token");

    assertSame(camelCase, OauthPasswordAsToken.apply(camelCase));
  }

  @Test
  void shouldResolveNonBlankAuthenticatorAndPasswordWhenSiblingCasingsAreBlank() {
    Properties input = new Properties();
    input.setProperty("AUTHENTICATOR", "   ");
    input.setProperty("Authenticator", "OAuth");
    input.setProperty("PASSWORD", "");
    input.setProperty("Password", "fresh-pool-token");
    input.setProperty("TOKEN", "  ");

    Properties resolved = OauthPasswordAsToken.apply(input);

    assertEquals("fresh-pool-token", resolved.getProperty("token"));
    assertFalse(resolved.containsKey("PASSWORD"));
    assertFalse(resolved.containsKey("Password"));
    assertFalse(resolved.containsKey("TOKEN"));
    assertEquals("OAuth", resolved.getProperty("Authenticator"));
  }

  @Test
  void shouldIgnoreNonStringKeysAndValuesWithoutThrowingAndPreserveUnrelatedEntries() {
    Properties nonStringAuth = new Properties();
    nonStringAuth.put("authenticator", Integer.valueOf(42));
    nonStringAuth.setProperty("password", "pool-token");
    assertSame(nonStringAuth, OauthPasswordAsToken.apply(nonStringAuth));

    Properties nonStringPass = new Properties();
    nonStringPass.setProperty("authenticator", "OAUTH");
    nonStringPass.put("password", new char[] {'s', 'e', 'c', 'r', 'e', 't'});
    assertSame(nonStringPass, OauthPasswordAsToken.apply(nonStringPass));

    Properties missingAuth = new Properties();
    missingAuth.setProperty("password", "pool-token");
    assertSame(missingAuth, OauthPasswordAsToken.apply(missingAuth));

    Properties missingPassword = new Properties();
    missingPassword.setProperty("authenticator", "OAUTH");
    assertSame(missingPassword, OauthPasswordAsToken.apply(missingPassword));

    Properties mixedObjects = new Properties();
    mixedObjects.put(Integer.valueOf(99), "non-string-key");
    mixedObjects.put("token", Integer.valueOf(7));
    mixedObjects.put("token_file_path", Boolean.FALSE);
    mixedObjects.setProperty("authenticator", "OAUTH");
    mixedObjects.setProperty("password", "promoted-token");

    Properties resolved = OauthPasswordAsToken.apply(mixedObjects);

    assertEquals("promoted-token", resolved.getProperty("token"));
    assertFalse(resolved.containsKey("password"));
    assertEquals("non-string-key", resolved.get(Integer.valueOf(99)));
    assertEquals(Boolean.FALSE, resolved.get("token_file_path"));
  }

  @Test
  @SuppressWarnings("unchecked")
  void shouldForwardOauthPasswordAsTokenWithoutPasswordOptionOnStandardAndAutoConnections()
      throws Exception {
    CoreDriverApi standardCoreApi =
        SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    Properties props = new Properties();
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    props.setProperty("PASSWORD", "hikari-rotated-oauth-token");

    try (SnowflakeConnectionImpl conn =
        new SnowflakeConnectionImpl(
            "jdbc:snowflake://test.snowflakecomputing.com?authenticator=OAUTH",
            props,
            standardCoreApi)) {
      ArgumentCaptor<Map<String, ConfigSetting>> optionsCaptor = ArgumentCaptor.forClass(Map.class);
      verify(standardCoreApi).connectionSetOptions(any(), optionsCaptor.capture());
      verify(standardCoreApi, never()).connectionSetOptionsForDefaultProfile(any(), any());
      Map<String, ConfigSetting> sent = optionsCaptor.getValue();

      assertEquals("OAUTH", sent.get("authenticator").getStringValue());
      assertEquals("hikari-rotated-oauth-token", sent.get("token").getStringValue());
      assertFalse(sent.containsKey("password"));
      assertFalse(sent.containsKey("PASSWORD"));
      assertFalse(conn.isClosed());
    }

    CoreDriverApi autoCoreApi = SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    Properties autoProps = new Properties();
    autoProps.setProperty("Authenticator", "oauth");
    autoProps.setProperty("password", "auto-profile-oauth-token");

    try (SnowflakeConnectionImpl autoConn =
        new SnowflakeConnectionImpl(
            "jdbc:snowflake:auto", autoProps, autoCoreApi, ignored -> null)) {
      ArgumentCaptor<Map<String, ConfigSetting>> autoCaptor = ArgumentCaptor.forClass(Map.class);
      verify(autoCoreApi).connectionSetOptionsForDefaultProfile(any(), autoCaptor.capture());
      verify(autoCoreApi, never()).connectionSetOptions(any(), any());
      Map<String, ConfigSetting> sentAuto = autoCaptor.getValue();

      assertEquals("oauth", sentAuto.get("authenticator").getStringValue());
      assertEquals("auto-profile-oauth-token", sentAuto.get("token").getStringValue());
      assertFalse(sentAuto.containsKey("password"));
      assertFalse(autoConn.isClosed());
    }
  }

  @Test
  @SuppressWarnings("unchecked")
  void shouldPromoteDataSourceOauthPasswordToTokenOrPreserveExplicitOauthToken() throws Exception {
    CoreDriverApi poolCoreApi = SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    AtomicReference<Properties> capturedPoolProps = new AtomicReference<>();
    SnowflakeBasicDataSource poolDs =
        new SnowflakeBasicDataSource() {
          @Override
          protected Connection openConnection(String url, Properties properties) {
            capturedPoolProps.set(properties);
            return SnowflakeConnectionImplTestFixtures.boundary(
                new SnowflakeConnectionImpl(url, properties, poolCoreApi));
          }
        };
    poolDs.setServerName("test.snowflakecomputing.com");
    poolDs.setAuthenticator("OAUTH");

    try (Connection conn = poolDs.getConnection("oauth_user", "ds-rotated-token")) {
      assertFalse(conn.isClosed());
    }
    assertEquals("oauth_user", capturedPoolProps.get().getProperty("user"));
    assertEquals("ds-rotated-token", capturedPoolProps.get().getProperty("password"));

    ArgumentCaptor<Map<String, ConfigSetting>> poolCaptor = ArgumentCaptor.forClass(Map.class);
    verify(poolCoreApi).connectionSetOptions(any(), poolCaptor.capture());
    Map<String, ConfigSetting> sentPool = poolCaptor.getValue();
    assertEquals("OAUTH", sentPool.get("authenticator").getStringValue());
    assertEquals("ds-rotated-token", sentPool.get("token").getStringValue());
    assertFalse(sentPool.containsKey("password"));

    CoreDriverApi explicitCoreApi =
        SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    SnowflakeDataSource explicitDs =
        new SnowflakeBasicDataSource() {
          @Override
          protected Connection openConnection(String url, Properties properties) {
            return SnowflakeConnectionImplTestFixtures.boundary(
                new SnowflakeConnectionImpl(url, properties, explicitCoreApi));
          }
        };
    explicitDs.setUrl("jdbc:snowflake://test.snowflakecomputing.com");
    explicitDs.setAccount("test_account");
    explicitDs.setOauthToken("explicit-oauth-token");

    try (Connection conn = explicitDs.getConnection("oauth_user", "fallback-password")) {
      assertFalse(conn.isClosed());
    }

    ArgumentCaptor<Map<String, ConfigSetting>> explicitCaptor = ArgumentCaptor.forClass(Map.class);
    verify(explicitCoreApi).connectionSetOptions(any(), explicitCaptor.capture());
    Map<String, ConfigSetting> sentExplicit = explicitCaptor.getValue();
    assertEquals("OAUTH", sentExplicit.get("authenticator").getStringValue());
    assertEquals("explicit-oauth-token", sentExplicit.get("token").getStringValue());
    assertEquals("fallback-password", sentExplicit.get("password").getStringValue());
  }

  private static Stream<Arguments> oauthDpopOptionForwardingCases() {
    return Stream.of(
        Arguments.of("OAUTH", Boolean.TRUE, "true", "pool-dpop-token", true),
        Arguments.of("OAUTH_CLIENT_CREDENTIALS", "true", Boolean.FALSE, "client-secret-pw", false),
        Arguments.of(
            "OAUTH_AUTHORIZATION_CODE", Boolean.TRUE, Boolean.TRUE, "auth-code-pw", false));
  }

  @ParameterizedTest(name = "authenticator={0}, enableDpopBoundSession={1}, oauthEnableDpop={2}")
  @MethodSource("oauthDpopOptionForwardingCases")
  @SuppressWarnings("unchecked")
  void shouldForwardDpopBoundSessionOptionsAcrossOauthAuthenticators(
      String authenticator,
      Object enableDpopBoundSession,
      Object oauthEnableDpop,
      String passwordValue,
      boolean shouldPromotePasswordToToken)
      throws Exception {
    CoreDriverApi mockCoreApi = SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    Properties props = new Properties();
    props.setProperty("account", "test_account");
    props.setProperty("user", "test_user");
    props.setProperty("authenticator", authenticator);
    props.setProperty("password", passwordValue);
    props.put("enable_dpop_bound_session", enableDpopBoundSession);
    props.put("oauth_enable_dpop", oauthEnableDpop);

    try (SnowflakeConnectionImpl conn =
        new SnowflakeConnectionImpl(
            "jdbc:snowflake://test.snowflakecomputing.com", props, mockCoreApi)) {
      ArgumentCaptor<Map<String, ConfigSetting>> optionsCaptor = ArgumentCaptor.forClass(Map.class);
      verify(mockCoreApi).connectionSetOptions(any(), optionsCaptor.capture());
      Map<String, ConfigSetting> sent = optionsCaptor.getValue();

      assertEquals(authenticator, sent.get("authenticator").getStringValue());
      if (enableDpopBoundSession instanceof Boolean) {
        assertEquals(
            ((Boolean) enableDpopBoundSession).booleanValue(),
            sent.get("enable_dpop_bound_session").getBoolValue());
      } else {
        assertEquals(
            enableDpopBoundSession.toString(),
            sent.get("enable_dpop_bound_session").getStringValue());
      }
      if (oauthEnableDpop instanceof Boolean) {
        assertEquals(
            ((Boolean) oauthEnableDpop).booleanValue(),
            sent.get("oauth_enable_dpop").getBoolValue());
      } else {
        assertEquals(oauthEnableDpop.toString(), sent.get("oauth_enable_dpop").getStringValue());
      }

      if (shouldPromotePasswordToToken) {
        assertEquals(passwordValue, sent.get("token").getStringValue());
        assertFalse(sent.containsKey("password"));
      } else {
        assertEquals(passwordValue, sent.get("password").getStringValue());
        assertFalse(sent.containsKey("token"));
      }
      assertFalse(conn.isClosed());
    }
  }

  @Test
  void shouldDecodeWiremockRequestBodyAcrossDirectBase64GzipAndCorruptGzipPayloads()
      throws Exception {
    ObjectNode directBodyNode = objectNode();
    directBodyNode.put("body", "{\"data\":{\"AUTHENTICATOR\":\"OAUTH\"}}");
    directBodyNode.put(
        "bodyAsBase64",
        Base64.getEncoder().encodeToString("ignored".getBytes(StandardCharsets.UTF_8)));
    assertEquals(
        "{\"data\":{\"AUTHENTICATOR\":\"OAUTH\"}}", WiremockClient.requestBody(directBodyNode));

    ObjectNode nullBodyPlainBase64 = objectNode();
    nullBodyPlainBase64.putNull("body");
    nullBodyPlainBase64.put(
        "bodyAsBase64",
        Base64.getEncoder()
            .encodeToString("{\"data\":{\"TOKEN\":\"plain\"}}".getBytes(StandardCharsets.UTF_8)));
    assertEquals(
        "{\"data\":{\"TOKEN\":\"plain\"}}", WiremockClient.requestBody(nullBodyPlainBase64));

    ObjectNode emptyBase64 = objectNode();
    emptyBase64.put("bodyAsBase64", "");
    assertEquals("", WiremockClient.requestBody(emptyBase64));

    ObjectNode twoByteGzipHeaderOnly = objectNode();
    twoByteGzipHeaderOnly.put(
        "bodyAsBase64", Base64.getEncoder().encodeToString(new byte[] {0x1f, (byte) 0x8b}));
    assertEquals(
        new String(new byte[] {0x1f, (byte) 0x8b}, StandardCharsets.UTF_8),
        WiremockClient.requestBody(twoByteGzipHeaderOnly));

    byte[] firstByteMatchesOnly = new byte[] {0x1f, 0x41, 0x42};
    ObjectNode partialMagicFirst = objectNode();
    partialMagicFirst.put("bodyAsBase64", Base64.getEncoder().encodeToString(firstByteMatchesOnly));
    assertEquals("\u001fAB", WiremockClient.requestBody(partialMagicFirst));

    byte[] secondByteMatchesOnly = new byte[] {0x41, (byte) 0x8b, 0x42};
    ObjectNode partialMagicSecond = objectNode();
    partialMagicSecond.put(
        "bodyAsBase64", Base64.getEncoder().encodeToString(secondByteMatchesOnly));
    assertEquals(
        new String(secondByteMatchesOnly, StandardCharsets.UTF_8),
        WiremockClient.requestBody(partialMagicSecond));

    String expectedJson = "{\"data\":{\"AUTHENTICATOR\":\"OAUTH\",\"TOKEN\":\"gzipped-token\"}}";
    ByteArrayOutputStream gzipBytes = new ByteArrayOutputStream();
    try (GZIPOutputStream gzipOut = new GZIPOutputStream(gzipBytes)) {
      gzipOut.write(expectedJson.getBytes(StandardCharsets.UTF_8));
    }
    ObjectNode gzipNode = objectNode();
    gzipNode.put("bodyAsBase64", Base64.getEncoder().encodeToString(gzipBytes.toByteArray()));
    assertEquals(expectedJson, WiremockClient.requestBody(gzipNode));

    ObjectNode corruptGzipNode = objectNode();
    corruptGzipNode.put(
        "bodyAsBase64",
        Base64.getEncoder().encodeToString(new byte[] {0x1f, (byte) 0x8b, 0x08, 0x00, 0x01}));
    UncheckedIOException corruptEx =
        assertThrows(UncheckedIOException.class, () -> WiremockClient.requestBody(corruptGzipNode));
    assertEquals("Failed to decompress recorded request body", corruptEx.getMessage());
    assertInstanceOf(IOException.class, corruptEx.getCause());
  }

  @Test
  void shouldFailInFlightExecuteQueryWithStatementClosedWhenConnectionIsClosedConcurrently()
      throws Exception {
    CoreDriverApi mockCoreApi = SnowflakeConnectionImplTestFixtures.newMockCoreApiWithCloseStubs();
    StatementHandle stmtHandle = StatementHandle.newBuilder().setId(11).setMagic(1100).build();
    ResultSetHandle rsHandle = ResultSetHandle.newBuilder().setId(77).setMagic(7700).build();
    when(mockCoreApi.statementNew(any()))
        .thenReturn(StatementNewResponse.newBuilder().setStmtHandle(stmtHandle).build());
    when(mockCoreApi.statementRelease(any()))
        .thenReturn(StatementReleaseResponse.getDefaultInstance());
    when(mockCoreApi.resultSetRelease(any()))
        .thenReturn(ResultSetReleaseResponse.getDefaultInstance());
    when(mockCoreApi.resultSetGetStream(rsHandle))
        .thenReturn(ResultSetGetStreamResponse.getDefaultInstance());

    CountDownLatch executing = new CountDownLatch(1);
    CountDownLatch connectionClosed = new CountDownLatch(1);
    @SuppressWarnings("unchecked")
    Future<ExecuteQueryResponse> inFlightQuery = mock(Future.class);
    when(inFlightQuery.get())
        .thenAnswer(
            invocation -> {
              executing.countDown();
              assertTrue(connectionClosed.await(10, TimeUnit.SECONDS));
              return ExecuteQueryResponse.newBuilder()
                  .setSingle(
                      ResultSetResponse.newBuilder()
                          .setResultSetHandle(rsHandle)
                          .setResultDescriptor(
                              ResultSetDescriptor.newBuilder()
                                  .setQueryId("qid-conn-close-in-flight")
                                  .setStatementTypeId(0x3100L)
                                  .setRowsAffected(1L)))
                  .build();
            });
    when(mockCoreApi.statementExecuteQuery(any(), isNull(), eq(0))).thenReturn(inFlightQuery);

    SnowflakeConnectionImpl rawConn =
        SnowflakeConnectionImplTestFixtures.newTestConnection(mockCoreApi);
    ExecutorService executor = Executors.newSingleThreadExecutor();
    try (Connection boundaryConn = SnowflakeConnectionImplTestFixtures.boundary(rawConn);
        Statement stmt = boundaryConn.createStatement()) {
      Future<ResultSet> running = executor.submit(() -> stmt.executeQuery("SELECT 1"));
      assertTrue(executing.await(10, TimeUnit.SECONDS));

      boundaryConn.close();
      connectionClosed.countDown();

      ExecutionException failure =
          assertThrows(ExecutionException.class, () -> running.get(10, TimeUnit.SECONDS));
      SnowflakeSQLException sqlEx =
          assertInstanceOf(SnowflakeSQLException.class, failure.getCause());
      assertEquals(ErrorCode.STATEMENT_CLOSED.getMessageCode(), sqlEx.getErrorCode());
      assertNull(sqlEx.getSQLState());
      assertTrue(stmt.isClosed());
      assertTrue(boundaryConn.isClosed());
      verify(mockCoreApi).resultSetRelease(rsHandle);
    } finally {
      executor.shutdownNow();
    }
  }
}
