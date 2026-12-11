package net.snowflake.client.internal.unicore;

import lombok.Value;

public interface CoreTransport {
  int CODE_SUCCESS = 0;
  int CODE_APPLICATION_ERROR = 1;
  int CODE_TRANSPORT_ERROR = 2;

  @Value
  class TransportResponse {
    int code;
    byte[] responseBytes;
  }

  TransportResponse handleMessage(String serviceName, String methodName, byte[] requestBytes)
      throws TransportException;

  /**
   * Submit a message asynchronously. Returns immediately with a {@link CoreFuture} completed by the
   * transport when the core operation finishes.
   */
  CoreFuture<TransportResponse> handleMessageAsync(
      String serviceName, String methodName, byte[] requestBytes) throws TransportException;

  /**
   * Cancel the in-flight operation identified by {@code handle}. No-op for unknown or already
   * completed handles. Safe to call from a thread other than the one awaiting the future.
   */
  void cancel(long handle);
}
