package net.snowflake.client.internal.api.implementation.parameters;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertSame;

import java.util.Properties;
import org.junit.jupiter.api.Test;

class OauthPasswordAsTokenTest {

  @Test
  void shouldMoveThePasswordToTheTokenWhenOauthHasNoToken() {
    Properties input = properties("authenticator", "OAUTH", "password", "pool-token");

    Properties resolved = OauthPasswordAsToken.apply(input);

    assertEquals("pool-token", resolved.getProperty("token"));
    assertNull(resolved.getProperty("password"));
    assertEquals("pool-token", input.getProperty("password"));
    assertNull(input.getProperty("token"));
  }

  @Test
  void shouldMatchAuthenticatorAndKeysIgnoringCase() {
    Properties resolved =
        OauthPasswordAsToken.apply(properties("Authenticator", "oauth", "PASSWORD", "tok"));

    assertEquals("tok", resolved.getProperty("token"));
    assertFalse(resolved.containsKey("PASSWORD"));
  }

  @Test
  void shouldKeepAnExplicitToken() {
    Properties input = properties("authenticator", "OAUTH", "password", "pw", "token", "explicit");

    assertSame(input, OauthPasswordAsToken.apply(input));
  }

  @Test
  void shouldKeepAnExplicitTokenFilePath() {
    Properties input =
        properties("authenticator", "OAUTH", "password", "pw", "token_file_path", "/tmp/t");

    assertSame(input, OauthPasswordAsToken.apply(input));
  }

  @Test
  void shouldTreatABlankTokenAsMissing() {
    Properties resolved =
        OauthPasswordAsToken.apply(
            properties("authenticator", "OAUTH", "password", "pw", "token", " "));

    assertEquals("pw", resolved.getProperty("token"));
    assertNull(resolved.getProperty("password"));
  }

  @Test
  void shouldKeepTheExplicitTokenWhenAnotherCasingOfTokenIsBlank() {
    Properties input =
        properties("authenticator", "OAUTH", "password", "pw", "token", "", "Token", "explicit");

    assertSame(input, OauthPasswordAsToken.apply(input));
  }

  @Test
  void shouldDropEveryCasingOfPasswordAndTokenWhenMovingThePassword() {
    Properties resolved =
        OauthPasswordAsToken.apply(
            properties(
                "authenticator",
                "OAUTH",
                "PASSWORD",
                "pw",
                "password",
                " ",
                "TOKEN",
                "",
                "Token",
                " "));

    assertEquals(
        properties("authenticator", "OAUTH", "token", "pw"),
        resolved,
        "only the authenticator and the new token remain");
  }

  @Test
  void shouldIgnoreABlankPassword() {
    Properties input = properties("authenticator", "OAUTH", "password", " ");

    assertSame(input, OauthPasswordAsToken.apply(input));
  }

  @Test
  void shouldLeaveOtherAuthenticatorsAlone() {
    Properties input = properties("authenticator", "OAUTH_CLIENT_CREDENTIALS", "password", "pw");

    assertSame(input, OauthPasswordAsToken.apply(input));
  }

  private static Properties properties(String... keysAndValues) {
    Properties properties = new Properties();
    for (int i = 0; i < keysAndValues.length; i += 2) {
      properties.setProperty(keysAndValues[i], keysAndValues[i + 1]);
    }
    return properties;
  }
}
