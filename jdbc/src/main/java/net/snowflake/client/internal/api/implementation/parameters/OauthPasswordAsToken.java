package net.snowflake.client.internal.api.implementation.parameters;

import static net.snowflake.client.internal.util.StringUtil.isBlank;

import java.util.Properties;
import lombok.AccessLevel;
import lombok.NoArgsConstructor;

/**
 * Carries an OAuth access token in the {@code password} property when {@code authenticator=OAUTH}
 * has no {@code token}.
 *
 * <p>A connection pool such as HikariCP knows only a user name and a password, and it can replace
 * only those when it renews a connection. A pool that has to hand a fresh access token to the
 * driver therefore puts it in the password field.
 *
 * <p>A non-blank {@code token} or {@code token_file_path} takes precedence. The password is removed
 * once it becomes the token, so it is sent once and only as the token. Property names match
 * ignoring case; a name present in several casings counts as set when any of them is non-blank. The
 * input is returned as is when nothing changes.
 */
@NoArgsConstructor(access = AccessLevel.PRIVATE)
public final class OauthPasswordAsToken {

  public static Properties apply(Properties properties) {
    if (!"OAUTH".equalsIgnoreCase(firstNonBlankValue(properties, "authenticator"))
        || firstNonBlankValue(properties, "token") != null
        || firstNonBlankValue(properties, "token_file_path") != null) {
      return properties;
    }
    String password = firstNonBlankValue(properties, "password");
    if (password == null) {
      return properties;
    }
    Properties resolved = new Properties();
    resolved.putAll(properties);
    removeAllCasings(resolved, "password");
    removeAllCasings(resolved, "token");
    resolved.setProperty("token", password);
    return resolved;
  }

  private static String firstNonBlankValue(Properties properties, String name) {
    for (Object key : properties.keySet()) {
      if (key instanceof String && ((String) key).equalsIgnoreCase(name)) {
        Object value = properties.get(key);
        if (value instanceof String && !isBlank((String) value)) {
          return (String) value;
        }
      }
    }
    return null;
  }

  private static void removeAllCasings(Properties properties, String name) {
    properties
        .keySet()
        .removeIf(key -> key instanceof String && ((String) key).equalsIgnoreCase(name));
  }
}
