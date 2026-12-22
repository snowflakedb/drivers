package net.snowflake.client.internal.unicore;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.File;
import java.io.IOException;
import java.lang.reflect.Method;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;
import java.util.logging.StreamHandler;
import net.snowflake.client.internal.api.implementation.exception.CoreException;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.parallel.Isolated;

/** JNI round-trip and async log delivery probes; needs {@code jdbc_bridge} on {@code CORE_PATH}. */
@Isolated("mutates JUL logger levels and flushes global core log queue")
public class CoreLoggingBridgeTest {

  @BeforeEach
  void assumeNativeBridgeLoaded() {
    String corePath = System.getenv("CORE_PATH");
    Assumptions.assumeTrue(
        corePath != null && new File(corePath).exists(),
        "jdbc_bridge native library not built; skipping JNI round-trip probe");
  }

  private static void emitInfo(String message, String loggerName) {
    assertEquals(
        CoreLoggingBridge.CORE_DELIVERED,
        CoreLoggingBridge.logEvent(
            2, message, "CoreLoggingBridgeTest.java", 1, "test", loggerName));
  }

  private static List<String> withCapture(String loggerName, Runnable onPublish, Runnable body) {
    List<String> messages = new CopyOnWriteArrayList<>();
    StreamHandler handler =
        new StreamHandler() {
          @Override
          public void publish(LogRecord record) {
            messages.add(record.getMessage());
            onPublish.run();
          }
        };
    CoreLoggingBridge.flushLogs();
    Logger logger = Logger.getLogger(loggerName);
    Level savedLevel = logger.getLevel();
    logger.setLevel(Level.INFO);
    logger.addHandler(handler);
    try {
      body.run();
      assertTrue(CoreLoggingBridge.flushLogs());
      return messages;
    } finally {
      logger.removeHandler(handler);
      logger.setLevel(savedLevel);
    }
  }

  @Test
  public void shouldReturnDeliveredWhenNativeBridgeIsLoaded() {
    try {
      int status =
          CoreLoggingBridge.logEvent(
              2,
              "jni round-trip probe",
              "CoreLoggingBridgeTest.java",
              1,
              "shouldReturnDeliveredWhenNativeBridgeIsLoaded",
              "net.snowflake.client.internal.unicore.CoreLoggingBridgeTest");
      assertEquals(CoreLoggingBridge.CORE_DELIVERED, status);
      assertTrue(CoreLoggingBridge.flushLogs());
    } catch (UnsatisfiedLinkError e) {
      Assumptions.assumeTrue(
          false, "jdbc_bridge missing nativeLogEvent symbol; rebuild jdbc_bridge");
    }
  }

  @Test
  public void shouldDeliverLogsAsynchronouslyInFifoOrderAndFlush() {
    String loggerName = "net.snowflake.client.test.asyncFifo";
    long emitterThreadId = Thread.currentThread().getId();
    List<Long> deliveryThreads = new CopyOnWriteArrayList<>();
    List<String> deliveryThreadNames = new CopyOnWriteArrayList<>();
    List<String> expected = new ArrayList<>();
    List<String> messages =
        withCapture(
            loggerName,
            () -> {
              deliveryThreads.add(Thread.currentThread().getId());
              deliveryThreadNames.add(Thread.currentThread().getName());
            },
            () -> {
              for (int i = 0; i < 20; i++) {
                expected.add("async-fifo-" + i);
                emitInfo("async-fifo-" + i, loggerName);
              }
            });
    assertEquals(expected, messages);
    assertTrue(deliveryThreads.stream().allMatch(tid -> tid != emitterThreadId));
    assertEquals(Collections.nCopies(expected.size(), "sf-log-drain"), deliveryThreadNames);
  }

  @Test
  public void shouldNotDeadlockWhenHandlerInvokesCoreTransportRpc() {
    CoreDriverApi api = ProtobufApis.coreDriverApi;
    DatabaseDriverV1.DatabaseHandle dbHandle = api.databaseNew().getDbHandle();
    DatabaseDriverV1.ConnectionHandle connHandle = api.connectionNew().getConnHandle();
    DatabaseDriverV1.WrapperIdentity identity =
        DatabaseDriverV1.WrapperIdentity.newBuilder().setDriverName("test_reentry").build();
    AtomicBoolean handlerInvoked = new AtomicBoolean();
    List<Throwable> handlerErrors = new CopyOnWriteArrayList<>();
    try {
      // First connectionInit stores wrapper identity; the second overwrites it and emits a core
      // WARN while holding the connection mutex.
      assertThrows(CoreException.class, () -> api.connectionInit(connHandle, dbHandle, identity));
      withCapture(
          "net.snowflake.client.CoreLogger",
          () -> {
            if (handlerInvoked.compareAndSet(false, true)) {
              try {
                api.connectionIsClosed(connHandle);
              } catch (Throwable t) {
                handlerErrors.add(t);
              }
            }
          },
          () ->
              assertThrows(
                  CoreException.class, () -> api.connectionInit(connHandle, dbHandle, identity)));
    } finally {
      api.connectionRelease(connHandle);
      api.databaseRelease(dbHandle);
    }
    assertEquals(Collections.emptyList(), handlerErrors);
    assertTrue(handlerInvoked.get());
  }

  @Test
  public void shouldDeliverLogsWhenDriverIsLoadedInChildClassLoader() throws Exception {
    Path probeClasspath =
        Paths.get(
                CoreLoggingBridgeTest.class
                    .getProtectionDomain()
                    .getCodeSource()
                    .getLocation()
                    .toURI())
            .toAbsolutePath()
            .normalize();
    String driverClasspath = buildDriverClasspathExcluding(probeClasspath);
    String javaBin = Paths.get(System.getProperty("java.home"), "bin", "java").toString();

    Path outputFile = Files.createTempFile("child-cl-probe", ".log");
    Process process = null;
    try {
      ProcessBuilder pb =
          new ProcessBuilder(
              javaBin, "-cp", probeClasspath.toString(), ChildClassLoaderProbe.class.getName());
      pb.environment().put("SNOWFLAKE_TEST_DRIVER_CLASSPATH", driverClasspath);
      pb.redirectErrorStream(true);
      pb.redirectOutput(outputFile.toFile());
      process = pb.start();
      boolean finished = process.waitFor(30, TimeUnit.SECONDS);
      if (!finished) {
        process.destroyForcibly();
        process.waitFor(5, TimeUnit.SECONDS);
      }
      String output = new String(Files.readAllBytes(outputFile), StandardCharsets.UTF_8);
      assertTrue(finished, "Child JVM timed out:\n" + output);
      assertEquals(0, process.exitValue(), "Child classloader log probe failed:\n" + output);
    } finally {
      if (process != null && process.isAlive()) {
        process.destroyForcibly();
        try {
          process.waitFor(5, TimeUnit.SECONDS);
        } catch (InterruptedException e) {
          Thread.currentThread().interrupt();
        }
      }
      try {
        Files.deleteIfExists(outputFile);
      } catch (IOException ignored) {
        // Best-effort cleanup so a lingering Windows file lock does not mask a test failure.
      }
    }
  }

  private static String buildDriverClasspathExcluding(Path excludedEntry) {
    StringBuilder driverEntries = new StringBuilder();
    for (String entry : System.getProperty("java.class.path").split(File.pathSeparator)) {
      if (entry.isEmpty()) {
        continue;
      }
      Path normalized = Paths.get(entry).toAbsolutePath().normalize();
      if (normalized.equals(excludedEntry)) {
        continue;
      }
      if (driverEntries.length() > 0) {
        driverEntries.append(File.pathSeparatorChar);
      }
      driverEntries.append(entry);
    }
    return driverEntries.toString();
  }

  /**
   * Entry point for the child JVM that loads the JDBC driver in an isolated {@link URLClassLoader}
   * absent from the system classpath, verifying {@code sf-log-drain} does not rely on system
   * classloader {@code FindClass}.
   */
  public static final class ChildClassLoaderProbe {
    public static void main(String[] args) throws Exception {
      try {
        Class.forName("net.snowflake.client.internal.log.SFLoggerFactory");
        System.err.println("SFLoggerFactory must not be on the system classpath");
        System.exit(2);
      } catch (ClassNotFoundException expected) {
        // Expected: driver classes live only in the child URLClassLoader below.
      }

      String driverCp = System.getenv("SNOWFLAKE_TEST_DRIVER_CLASSPATH");
      List<URL> urls = new ArrayList<>();
      for (String entry : driverCp.split(File.pathSeparator)) {
        if (!entry.isEmpty()) {
          urls.add(Paths.get(entry).toUri().toURL());
        }
      }

      String loggerName = "net.snowflake.client.test.childClassLoader";
      String expectedMessage = "child-classloader-probe";
      List<String> messages = new CopyOnWriteArrayList<>();
      StreamHandler handler =
          new StreamHandler() {
            @Override
            public void publish(LogRecord record) {
              messages.add(record.getMessage());
            }
          };
      Logger logger = Logger.getLogger(loggerName);
      logger.setLevel(Level.INFO);
      logger.addHandler(handler);

      try (URLClassLoader driverLoader =
          new URLClassLoader(
              urls.toArray(new URL[0]), java.sql.SQLException.class.getClassLoader())) {
        Class<?> bridge =
            Class.forName(
                "net.snowflake.client.internal.unicore.CoreLoggingBridge", true, driverLoader);
        Method logEvent =
            bridge.getMethod(
                "logEvent",
                int.class,
                String.class,
                String.class,
                int.class,
                String.class,
                String.class);
        Method flushLogs = bridge.getMethod("flushLogs", long.class);

        int status =
            (Integer)
                logEvent.invoke(
                    null, 2, expectedMessage, "ChildClassLoaderProbe.java", 1, "main", loggerName);
        if (status != 0) {
          System.err.println("logEvent returned non-zero status: " + status);
          System.exit(3);
        }
        boolean flushed = (Boolean) flushLogs.invoke(null, 5_000L);
        if (!flushed) {
          System.err.println("flushLogs returned false");
          System.exit(4);
        }
      } finally {
        logger.removeHandler(handler);
      }

      if (!Collections.singletonList(expectedMessage).equals(messages)) {
        System.err.println("Expected [" + expectedMessage + "] but captured: " + messages);
        System.exit(5);
      }
    }
  }
}
