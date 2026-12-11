package net.snowflake.client.internal.unicore;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import lombok.RequiredArgsConstructor;

/**
 * A {@link Future} representing an in-flight async RPC submitted through {@link
 * CoreTransport#handleMessageAsync}.
 *
 * <p>Awaiting parks in Java on the underlying CompletableFuture - not blocking inside native code.
 * Virtual threads are un-mounted and don't pin OS thread.
 *
 * <p>Decoding the response runs on the awaiting thread, not on the native thread completing future.
 * {@link #get()} decodes the raw response on each invocation without caching and is expected to be
 * called once.
 *
 * <p>Cancel forwards cancellation to the core, not cancelling the underlying CompletableFuture.
 * Awaiting consumers receive the core's structured cancellation error instead of a bare {@link
 * java.util.concurrent.CancellationException}.
 *
 * @param <T> decoded response type
 */
@RequiredArgsConstructor
public final class CoreFuture<T> implements Future<T> {

  /** Decodes a raw {@link CoreTransport.TransportResponse} into the typed response. */
  @FunctionalInterface
  public interface Decoder<T> {
    T decode(CoreTransport.TransportResponse response) throws TransportException;
  }

  private final CoreTransport transport;
  private final long handle;
  private final CompletableFuture<CoreTransport.TransportResponse> rawFuture;
  private final Decoder<T> decoder;

  private volatile boolean cancelled = false;

  public static CoreFuture<CoreTransport.TransportResponse> raw(
      CoreTransport transport,
      long handle,
      CompletableFuture<CoreTransport.TransportResponse> rawFuture) {
    return new CoreFuture<>(transport, handle, rawFuture, response -> response);
  }

  public <U> CoreFuture<U> withDecoder(Decoder<U> nextDecoder) {
    return new CoreFuture<>(transport, handle, rawFuture, nextDecoder);
  }

  @Override
  public T get() throws InterruptedException, ExecutionException {
    return decode(rawFuture.get());
  }

  @Override
  public T get(long timeout, TimeUnit unit)
      throws InterruptedException, ExecutionException, TimeoutException {
    return decode(rawFuture.get(timeout, unit));
  }

  private T decode(CoreTransport.TransportResponse response) throws ExecutionException {
    try {
      return decoder.decode(response);
    } catch (RuntimeException e) {
      throw new ExecutionException(e);
    }
  }

  @Override
  public boolean cancel(boolean mayInterruptIfRunning) {
    if (rawFuture.isDone()) {
      return false;
    }
    cancelled = true;
    transport.cancel(handle);
    return true;
  }

  @Override
  public boolean isCancelled() {
    return cancelled;
  }

  @Override
  public boolean isDone() {
    return rawFuture.isDone() || cancelled;
  }
}
