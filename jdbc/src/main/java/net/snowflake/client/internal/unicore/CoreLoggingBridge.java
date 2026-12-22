package net.snowflake.client.internal.unicore;

import lombok.AccessLevel;
import lombok.NoArgsConstructor;

/**
 * JNI bridge for sending wrapper (Java) log events into {@code sf_core}.
 *
 * <p>This is the outbound half of "logging via core": {@link
 * net.snowflake.client.internal.log.CoreLogger} calls {@link #logEvent} so a Java log is re-emitted
 * through core's single tracing pipeline (file, OTLP, in-band telemetry) and then handed back to
 * the originating Java logger by the bridge's {@code SFLoggerLayer}. See {@code
 * docs/logging/logging-architecture.md}.
 *
 * <p>{@link #logEvent} calls {@link NativeLibraryLoader#init()} before the first native call; a
 * genuine load failure surfaces as a {@code Throwable} the caller treats as "core unavailable" and
 * falls back to logging directly.
 */
@NoArgsConstructor(access = AccessLevel.PRIVATE)
public final class CoreLoggingBridge {

  /** {@link #nativeLogEvent} return code when core accepted the event. */
  public static final int CORE_DELIVERED = 0;

  /** Default timeout in milliseconds for {@link #flushLogs()}. */
  public static final long DEFAULT_FLUSH_TIMEOUT_MS = 5_000L;

  public static int logEvent(
      int level, String message, String file, int line, String function, String loggerName) {
    NativeLibraryLoader.init();
    return nativeLogEvent(level, message, file, line, function, loggerName);
  }

  /** Flushes pending core logs with {@link #DEFAULT_FLUSH_TIMEOUT_MS}. */
  public static boolean flushLogs() {
    return flushLogs(DEFAULT_FLUSH_TIMEOUT_MS);
  }

  /**
   * Waits up to {@code timeoutMs} ms (negative uses {@link #DEFAULT_FLUSH_TIMEOUT_MS}) for pending
   * core logs to reach JVM loggers; returns {@code false} on timeout or from the log drain thread.
   */
  public static boolean flushLogs(long timeoutMs) {
    long effectiveTimeoutMs = timeoutMs < 0 ? DEFAULT_FLUSH_TIMEOUT_MS : timeoutMs;
    return !NativeLibraryLoader.isLoaded() || nativeFlushLogs(effectiveTimeoutMs);
  }

  /**
   * Cached troubleshooting flag — resolved from native on first access. {@code -1} = unresolved,
   * {@code 0} = false, {@code 1} = true.
   */
  private static volatile int troubleshootingState = -1;

  /**
   * Returns {@code true} when troubleshooting mode is active. The state is resolved from native on
   * first call and cached; subsequent calls are a volatile read.
   *
   * <p>{@link CoreLogger} uses this to open its pre-filter gate so all wrapper logs reach the
   * diagnostic file layer.
   */
  public static boolean isTroubleshooting() {
    int s = troubleshootingState;
    if (s < 0) {
      s = resolveTroubleshootingFromNative();
    }
    return s != 0;
  }

  private static int resolveTroubleshootingFromNative() {
    try {
      NativeLibraryLoader.init();
      int val = nativeIsTroubleshooting() != 0 ? 1 : 0;
      troubleshootingState = val;
      return val;
    } catch (Exception | UnsatisfiedLinkError e) {
      troubleshootingState = 0;
      return 0;
    }
  }

  /**
   * Emit a wrapper log event through core.
   *
   * @param level wire level (0=ERROR, 1=WARN, 2=INFO, 3+=DEBUG)
   * @param message the fully formatted message
   * @param file source file (may be empty)
   * @param line source line (0 when unknown)
   * @param function source function (may be empty)
   * @param loggerName the originating Java logger name; core routes the round-trip back to it
   * @return {@link #CORE_DELIVERED} on success, non-zero when the pipeline is not initialised yet
   */
  static native int nativeLogEvent(
      int level, String message, String file, int line, String function, String loggerName);

  static native int nativeIsTroubleshooting();

  static native boolean nativeFlushLogs(long timeoutMs);
}
