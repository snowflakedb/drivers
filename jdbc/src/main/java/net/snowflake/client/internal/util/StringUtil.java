package net.snowflake.client.internal.util;

public class StringUtil {
  private static final int SQL_PREVIEW_LENGTH = 20;

  public static boolean isNullOrEmpty(String value) {
    return value == null || value.isEmpty();
  }

  public static boolean isBlank(String value) {
    return value == null || value.trim().isEmpty();
  }

  public static String truncateSql(String sql) {
    if (sql == null) {
      return null;
    }
    return sql.length() > SQL_PREVIEW_LENGTH ? sql.substring(0, SQL_PREVIEW_LENGTH) + "..." : sql;
  }

  public static String nullIfEmpty(String value) {
    return isNullOrEmpty(value) ? null : value;
  }
}
