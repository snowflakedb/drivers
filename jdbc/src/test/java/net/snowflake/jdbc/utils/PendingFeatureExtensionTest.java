package net.snowflake.jdbc.utils;

import static org.junit.jupiter.api.Assertions.assertDoesNotThrow;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

import java.lang.reflect.AnnotatedElement;
import java.lang.reflect.Method;
import java.util.Optional;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtensionContext;
import org.junit.jupiter.api.extension.InvocationInterceptor.Invocation;
import org.junit.jupiter.api.extension.ReflectiveInvocationContext;
import org.opentest4j.TestAbortedException;

/**
 * Hermetic self-tests for {@link PendingFeatureExtension}. Each test picks the new or the old
 * driver explicitly, so all of them run the same way against either driver jar.
 */
public class PendingFeatureExtensionTest {

  private final PendingFeatureExtension newDriver = new PendingFeatureExtension(() -> false);
  private final PendingFeatureExtension oldDriver = new PendingFeatureExtension(() -> true);

  @Test
  public void shouldAbortFailingPendingTestOnNewDriver() throws Exception {
    AssertionError failure = new AssertionError("legacy behavior missing");

    TestAbortedException aborted =
        assertThrows(
            TestAbortedException.class,
            () -> interceptMethod(contextFor(methodNamed("pending")), failing(failure)));

    assertSame(failure, aborted.getCause());
    assertTrue(aborted.getMessage().contains("SNOW-1"), aborted.getMessage());
    assertTrue(aborted.getMessage().contains("pending reason"), aborted.getMessage());
  }

  @Test
  public void shouldAbortFailingPendingTestTemplateOnNewDriver() throws Exception {
    RuntimeException failure = new IllegalStateException("boom");

    TestAbortedException aborted =
        assertThrows(
            TestAbortedException.class,
            () -> interceptTemplate(contextFor(methodNamed("pending")), failing(failure)));

    assertSame(failure, aborted.getCause());
  }

  @Test
  public void shouldFailPassingPendingTestOnNewDriver() throws Exception {
    AssertionError error =
        assertThrows(
            AssertionError.class,
            () -> interceptMethod(contextFor(methodNamed("pending")), passing()));

    assertTrue(error.getMessage().contains("remove @PendingFeature"), error.getMessage());
  }

  @Test
  public void shouldFailPassingPendingTestTemplateOnNewDriver() throws Exception {
    assertThrows(
        AssertionError.class,
        () -> interceptTemplate(contextFor(methodNamed("pending")), passing()));
  }

  @Test
  public void shouldKeepAssumptionAbortOfPendingTestOnNewDriver() throws Exception {
    TestAbortedException assumption = new TestAbortedException("assumption failed");

    TestAbortedException aborted =
        assertThrows(
            TestAbortedException.class,
            () -> interceptMethod(contextFor(methodNamed("pending")), failing(assumption)));

    assertSame(assumption, aborted);
  }

  @Test
  public void shouldFailPendingTestOnJvmErrorOnNewDriver() throws Exception {
    NoSuchMethodError failure = new NoSuchMethodError("broken classpath");

    NoSuchMethodError thrown =
        assertThrows(
            NoSuchMethodError.class,
            () -> interceptMethod(contextFor(methodNamed("pending")), failing(failure)));

    assertSame(failure, thrown);
  }

  @Test
  public void shouldApplyClassLevelPendingFeatureToNestedTestsOnNewDriver() throws Exception {
    ExtensionContext context =
        contextFor(Enclosing.Nested.class.getDeclaredMethod("plain"), Enclosing.Nested.class);

    assertThrows(
        TestAbortedException.class,
        () -> interceptMethod(context, failing(new AssertionError("legacy behavior missing"))));
  }

  @Test
  public void shouldPropagateFailureOfPendingTestOnOldDriver() throws Exception {
    AssertionError failure = new AssertionError("legacy behavior missing");

    AssertionError thrown =
        assertThrows(
            AssertionError.class,
            () -> interceptMethodOnOldDriver(contextFor(methodNamed("pending")), failing(failure)));

    assertSame(failure, thrown);
  }

  @Test
  public void shouldPassPassingPendingTestOnOldDriver() throws Exception {
    ExtensionContext context = contextFor(methodNamed("pending"));

    assertDoesNotThrow(() -> interceptMethodOnOldDriver(context, passing()));
    assertDoesNotThrow(() -> interceptTemplateOnOldDriver(context, passing()));
  }

  @Test
  public void shouldPropagateFailureOfUnannotatedTest() throws Exception {
    AssertionError failure = new AssertionError("plain failure");

    AssertionError thrown =
        assertThrows(
            AssertionError.class,
            () -> interceptMethod(contextFor(methodNamed("plain")), failing(failure)));

    assertSame(failure, thrown);
  }

  @Test
  public void shouldPassPassingUnannotatedTest() throws Exception {
    assertDoesNotThrow(() -> interceptMethod(contextFor(methodNamed("plain")), passing()));
  }

  private void interceptMethod(ExtensionContext context, Invocation<Void> invocation)
      throws Throwable {
    newDriver.interceptTestMethod(invocation, invocationContext(), context);
  }

  private void interceptTemplate(ExtensionContext context, Invocation<Void> invocation)
      throws Throwable {
    newDriver.interceptTestTemplateMethod(invocation, invocationContext(), context);
  }

  private void interceptMethodOnOldDriver(ExtensionContext context, Invocation<Void> invocation)
      throws Throwable {
    oldDriver.interceptTestMethod(invocation, invocationContext(), context);
  }

  private void interceptTemplateOnOldDriver(ExtensionContext context, Invocation<Void> invocation)
      throws Throwable {
    oldDriver.interceptTestTemplateMethod(invocation, invocationContext(), context);
  }

  @SuppressWarnings("unchecked")
  private static ReflectiveInvocationContext<Method> invocationContext() {
    return mock(ReflectiveInvocationContext.class);
  }

  private static Invocation<Void> passing() {
    return () -> null;
  }

  private static Invocation<Void> failing(Throwable failure) {
    return () -> {
      throw failure;
    };
  }

  private static Method methodNamed(String name) throws NoSuchMethodException {
    return Fixtures.class.getDeclaredMethod(name);
  }

  private static ExtensionContext contextFor(Method method) {
    return contextFor(method, Fixtures.class);
  }

  private static ExtensionContext contextFor(Method method, Class<?> testClass) {
    ExtensionContext context = mock(ExtensionContext.class);
    when(context.getElement()).thenReturn(Optional.<AnnotatedElement>of(method));
    when(context.getTestClass()).thenReturn(Optional.<Class<?>>of(testClass));
    return context;
  }

  static class Fixtures {
    @PendingFeature(value = "SNOW-1", reason = "pending reason")
    void pending() {}

    void plain() {}
  }

  @PendingFeature("SNOW-2")
  static class Enclosing {
    static class Nested {
      void plain() {}
    }
  }
}
