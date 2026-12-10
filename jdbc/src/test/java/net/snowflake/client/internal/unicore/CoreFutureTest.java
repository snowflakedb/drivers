package net.snowflake.client.internal.unicore;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import org.junit.jupiter.api.Test;

class CoreFutureTest {

  private static final class FakeCoreTransport implements CoreTransport {
    private final CompletableFuture<TransportResponse> future;
    private long cancelledHandle = -1;

    FakeCoreTransport(CompletableFuture<TransportResponse> future) {
      this.future = future;
    }

    @Override
    public TransportResponse handleMessage(String service, String method, byte[] request) {
      throw new UnsupportedOperationException("not used");
    }

    @Override
    public CoreFuture<TransportResponse> handleMessageAsync(
        String service, String method, byte[] request) {
      return CoreFuture.raw(this, 1L, future);
    }

    @Override
    public void cancel(long handle) {
      this.cancelledHandle = handle;
    }
  }

  @Test
  void shouldReturnDecodedResponseFromGet() throws Exception {
    CoreTransport.TransportResponse response =
        new CoreTransport.TransportResponse(CoreTransport.CODE_SUCCESS, new byte[] {1, 2, 3});
    CompletableFuture<CoreTransport.TransportResponse> raw =
        CompletableFuture.completedFuture(response);
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future =
        CoreFuture.raw(transport, 7L, raw).withDecoder(r -> "decoded:" + r.getCode());

    assertEquals("decoded:0", future.get());
    assertTrue(future.isDone());
    assertFalse(future.isCancelled());
  }

  @Test
  void shouldWrapDecoderFailureInExecutionException() {
    CoreTransport.TransportResponse response =
        new CoreTransport.TransportResponse(CoreTransport.CODE_TRANSPORT_ERROR, new byte[0]);
    CompletableFuture<CoreTransport.TransportResponse> raw =
        CompletableFuture.completedFuture(response);
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future =
        CoreFuture.raw(transport, 7L, raw)
            .withDecoder(
                r -> {
                  throw new TransportException("boom");
                });

    ExecutionException ex = assertThrows(ExecutionException.class, future::get);
    assertInstanceOf(TransportException.class, ex.getCause());
  }

  @Test
  void shouldWrapUnexpectedRuntimeExceptionFromDecoderInExecutionException() {
    CoreTransport.TransportResponse response =
        new CoreTransport.TransportResponse(CoreTransport.CODE_SUCCESS, new byte[0]);
    CompletableFuture<CoreTransport.TransportResponse> raw =
        CompletableFuture.completedFuture(response);
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future =
        CoreFuture.raw(transport, 7L, raw)
            .withDecoder(
                r -> {
                  throw new IllegalStateException("unexpected");
                });

    ExecutionException ex = assertThrows(ExecutionException.class, future::get);
    assertInstanceOf(IllegalStateException.class, ex.getCause());
  }

  @Test
  void shouldCallTransportCancelWhenCancelled() {
    CompletableFuture<CoreTransport.TransportResponse> raw = new CompletableFuture<>();
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future = CoreFuture.raw(transport, 42L, raw).withDecoder(r -> "ignored");

    assertTrue(future.cancel(true));
    assertEquals(42L, transport.cancelledHandle);
    assertTrue(future.isCancelled());
    assertTrue(future.isDone());
  }

  @Test
  void shouldReturnFalseWhenCancellingAlreadyCompletedFuture() {
    CompletableFuture<CoreTransport.TransportResponse> raw =
        CompletableFuture.completedFuture(
            new CoreTransport.TransportResponse(CoreTransport.CODE_SUCCESS, new byte[0]));
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future = CoreFuture.raw(transport, 42L, raw).withDecoder(r -> "done");

    assertFalse(future.cancel(true));
    assertEquals(-1L, transport.cancelledHandle);
    assertFalse(future.isCancelled());
    assertTrue(future.isDone());
  }

  @Test
  void shouldSupportTimedGet() {
    CompletableFuture<CoreTransport.TransportResponse> raw = new CompletableFuture<>();
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future = CoreFuture.raw(transport, 1L, raw).withDecoder(r -> "ignored");

    assertThrows(TimeoutException.class, () -> future.get(10, TimeUnit.MILLISECONDS));
    assertFalse(future.isDone());
  }

  @Test
  void shouldUnblockGetWhenCompletedFromAnotherThread() throws Exception {
    CompletableFuture<CoreTransport.TransportResponse> raw = new CompletableFuture<>();
    FakeCoreTransport transport = new FakeCoreTransport(raw);
    CoreFuture<String> future =
        CoreFuture.raw(transport, 9L, raw).withDecoder(r -> "code:" + r.getCode());

    Thread completer =
        new Thread(
            () ->
                raw.complete(
                    new CoreTransport.TransportResponse(CoreTransport.CODE_SUCCESS, new byte[0])));
    completer.start();

    assertEquals("code:0", future.get(5, TimeUnit.SECONDS));
    assertTrue(future.isDone());
    completer.join(5_000);
  }
}
