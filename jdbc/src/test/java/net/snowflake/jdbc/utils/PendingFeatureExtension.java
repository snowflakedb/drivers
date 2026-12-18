package net.snowflake.jdbc.utils;

import java.lang.reflect.Method;
import java.util.Optional;
import java.util.function.BooleanSupplier;
import org.junit.jupiter.api.extension.ExtensionContext;
import org.junit.jupiter.api.extension.InvocationInterceptor;
import org.junit.jupiter.api.extension.ReflectiveInvocationContext;
import org.opentest4j.TestAbortedException;

/** JUnit 5 interceptor backing {@link PendingFeature}. */
public class PendingFeatureExtension implements InvocationInterceptor {

  private final BooleanSupplier oldDriver;

  /** Used by JUnit: decides from the driver that is on the classpath. */
  public PendingFeatureExtension() {
    this(DriverCompatibility::isOldDriver);
  }

  /** Lets the self-test exercise both drivers without depending on the classpath. */
  PendingFeatureExtension(BooleanSupplier oldDriver) {
    this.oldDriver = oldDriver;
  }

  @Override
  public void interceptTestMethod(
      Invocation<Void> invocation,
      ReflectiveInvocationContext<Method> invocationContext,
      ExtensionContext extensionContext)
      throws Throwable {
    intercept(invocation, extensionContext);
  }

  @Override
  public void interceptTestTemplateMethod(
      Invocation<Void> invocation,
      ReflectiveInvocationContext<Method> invocationContext,
      ExtensionContext extensionContext)
      throws Throwable {
    intercept(invocation, extensionContext);
  }

  private void intercept(Invocation<Void> invocation, ExtensionContext context) throws Throwable {
    PendingFeature pending = findAnnotation(context);
    if (pending == null || oldDriver.getAsBoolean()) {
      invocation.proceed();
      return;
    }

    try {
      invocation.proceed();
    } catch (TestAbortedException e) {
      throw e;
    } catch (Exception | AssertionError t) {
      // JVM errors (OutOfMemoryError, NoSuchMethodError, ...) are not assertion failures, so they
      // stay failures instead of looking like a known gap.
      throw new TestAbortedException(describe(pending) + " still pending on new driver: " + t, t);
    }
    throw new AssertionError(
        describe(pending) + " passes on the new driver; remove @PendingFeature from this test");
  }

  private static String describe(PendingFeature pending) {
    return pending.reason().isEmpty()
        ? pending.value()
        : pending.value() + " (" + pending.reason() + ")";
  }

  private static PendingFeature findAnnotation(ExtensionContext ctx) {
    Optional<PendingFeature> onElement =
        ctx.getElement()
            .flatMap(element -> Optional.ofNullable(element.getAnnotation(PendingFeature.class)));
    if (onElement.isPresent()) {
      return onElement.get();
    }
    Class<?> testClass = ctx.getTestClass().orElse(null);
    while (testClass != null) {
      PendingFeature annotation = testClass.getAnnotation(PendingFeature.class);
      if (annotation != null) {
        return annotation;
      }
      testClass = testClass.getEnclosingClass();
    }
    return null;
  }
}
