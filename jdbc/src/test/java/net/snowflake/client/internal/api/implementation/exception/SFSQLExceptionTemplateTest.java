package net.snowflake.client.internal.api.implementation.exception;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertSame;

import java.io.IOException;
import java.sql.SQLException;
import net.snowflake.client.api.exception.ErrorCode;
import org.junit.jupiter.api.Test;

public class SFSQLExceptionTemplateTest {

  @Test
  public void shouldKeepNativeLibraryLoadFailureAtItsDriverSpecificCode() {
    assertEquals(200900, ErrorCode.NATIVE_LIBRARY_LOAD_FAILED.getMessageCode());
    assertEquals("08001", ErrorCode.NATIVE_LIBRARY_LOAD_FAILED.getSqlState());
    assertEquals(80, ErrorCode.values().length);
  }

  @Test
  public void shouldRenderTemplateWithoutArguments() {
    assertEquals(
        "Connection has been closed.",
        SFSQLException.fromErrorCode(ErrorCode.CONNECTION_CLOSED).getMessage());
  }

  @Test
  public void shouldRenderTemplateArguments() {
    assertEquals(
        "JDBC driver internal error: boom.",
        SFSQLException.fromErrorCode(ErrorCode.INTERNAL_ERROR, "boom").getMessage());
    assertEquals(
        "Invalid column index: 7",
        SFSQLException.fromErrorCode(ErrorCode.COLUMN_DOES_NOT_EXIST, 7).getMessage());
  }

  @Test
  public void shouldKeepCauseWhenRenderingTemplate() {
    IOException cause = new IOException("disk");

    SFSQLException carrier =
        SFSQLException.fromErrorCode(ErrorCode.INTERNAL_ERROR, cause, "read failed");
    SQLException rebuilt = carrier.toSQLException();

    assertEquals("JDBC driver internal error: read failed.", carrier.getMessage());
    assertSame(cause, carrier.getCause());
    assertSame(cause, rebuilt.getCause());
    assertEquals(200001, rebuilt.getErrorCode());
    assertEquals("XX000", rebuilt.getSQLState());
  }

  @Test
  public void shouldCollapseDoubledQuotesInTemplates() {
    assertEquals(
        "Statement 'select 1' cannot be executed using current API.",
        SFSQLException.fromErrorCode(
                ErrorCode.UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API, "select 1")
            .getMessage());
  }
}
