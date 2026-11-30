package net.snowflake.client.internal.util;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;

import org.junit.jupiter.api.Test;

public class StringUtilTest {

  @Test
  public void shouldKeepSqlAtThePreviewLengthUnchanged() {
    assertEquals("12345678901234567890", StringUtil.truncateSql("12345678901234567890"));
  }

  @Test
  public void shouldTruncateSqlLongerThanThePreviewLength() {
    assertEquals("12345678901234567890...", StringUtil.truncateSql("123456789012345678901"));
  }

  @Test
  public void shouldReturnNullWhenTruncatingNullSql() {
    assertNull(StringUtil.truncateSql(null));
  }
}
