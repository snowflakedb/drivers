package net.snowflake.jdbc.utils;

import org.junit.platform.launcher.LauncherSession;
import org.junit.platform.launcher.LauncherSessionListener;

/**
 * Drops the schema {@link TestSchema} created once all the tests of this JVM have run. Registered
 * through {@code META-INF/services}, so Gradle's test workers pick it up for every test task.
 */
public class TestSchemaSessionListener implements LauncherSessionListener {

  @Override
  public void launcherSessionClosed(LauncherSession session) {
    TestSchema.dropIfCreated();
  }
}
