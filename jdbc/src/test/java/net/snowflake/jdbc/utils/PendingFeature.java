package net.snowflake.jdbc.utils;

import java.lang.annotation.ElementType;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import java.lang.annotation.Target;
import org.junit.jupiter.api.extension.ExtendWith;

/**
 * Marks a test that pins legacy (old) JDBC driver behavior the universal driver does not match yet.
 *
 * <p>Against the old driver the test runs normally and must pass, proving the expected behavior.
 * The one exception is a bug shared with the old driver: the test body then starts with {@code
 * Assumptions.assumeFalse(DriverCompatibility.isOldDriver(), ...)}, so it is skipped on the old
 * driver too. Against the new driver an {@code Exception} or {@code AssertionError} is reported as
 * aborted (skipped) with the ticket in the reason, and a pass fails the test so the annotation is
 * removed once the gap is closed. JVM {@code Error}s such as {@code OutOfMemoryError} or {@code
 * NoSuchMethodError} still fail the test.
 *
 * <p>Limits:
 *
 * <ul>
 *   <li>Only the test method body is intercepted, so a failing {@code @BeforeEach} or
 *       {@code @BeforeAll} still fails the test.
 *   <li>{@code @ParameterizedTest} and {@code @RepeatedTest}: each invocation is judged separately.
 *       If only some rows fail on the new driver, the result is a mix of skips and
 *       "remove @PendingFeature" failures that no annotation edit resolves. Use it only when every
 *       row fails there, or split the failing rows into their own test.
 *   <li>{@code @TestFactory} is not intercepted, so the annotation has no effect and the test fails
 *       normally on the new driver.
 *   <li>A class-level annotation applies to the class and its nested classes, but it is not {@link
 *       java.lang.annotation.Inherited}: subclasses do not get it, although the {@code @ExtendWith}
 *       is inherited. Annotate each subclass.
 *   <li>A test that passes under the JSON result format also needs {@link SkipForJSONResultSet}.
 *   <li>Do not use it on {@code FipsBuildTest} or {@code SnowflakeDriverTlsStatusTest}: the FIPS
 *       fat-jar CI gate fails on skipped tests. No such gate exists for {@code referenceTest}.
 * </ul>
 *
 * <p>Usage:
 *
 * <pre>{@code
 * @Test
 * @PendingFeature(value = "SNOW-1234567", reason = "503 retry budget ends after ~6s")
 * void shouldKeepRetrying503ForAtLeastLegacyBudget() { ... }
 * }</pre>
 */
@Target({ElementType.METHOD, ElementType.TYPE})
@Retention(RetentionPolicy.RUNTIME)
@ExtendWith(PendingFeatureExtension.class)
public @interface PendingFeature {
  /** The SNOW ticket (e.g. "SNOW-1234567") or GitHub issue URL that tracks the gap. */
  String value();

  /** Short description of the missing behavior on the new driver. */
  String reason() default "";
}
