package net.snowflake.jdbc.utils;

import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import org.junit.jupiter.api.Test;

public class TestSchemaTest {

  @Test
  public void shouldNameSchemaAsUnquotedIdentifierUnderTheLengthLimit() {
    // When a schema name is generated
    String name = TestSchema.newSchemaName();

    // Then it is an unquoted identifier without underscores, which metadata calls would read as
    // wildcards
    assertTrue(name.matches("JDBCTEST[0-9A-F]{32}"), "schema name " + name);
    assertTrue(name.length() <= 255, "schema name length " + name.length());
  }

  @Test
  public void shouldGenerateDifferentNamesForParallelForks() {
    // When two names are generated
    String first = TestSchema.newSchemaName();
    String second = TestSchema.newSchemaName();

    // Then they differ, so parallel Gradle forks never share a schema
    assertNotEquals(first, second, "schema names");
  }
}
