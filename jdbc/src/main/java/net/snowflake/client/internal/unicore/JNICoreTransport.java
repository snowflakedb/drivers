package net.snowflake.client.internal.unicore;

import java.util.concurrent.CompletableFuture;
import net.snowflake.client.internal.log.SFLogger;
import net.snowflake.client.internal.log.SFLoggerFactory;

public class JNICoreTransport implements CoreTransport {
  private static final SFLogger logger = SFLoggerFactory.getLogger(JNICoreTransport.class);

  @Override
  public TransportResponse handleMessage(String serviceName, String methodName, byte[] requestBytes)
      throws TransportException {
    NativeLibraryLoader.init();
    logger.debug(
        "JNI transport request: service={}, method={}, requestBytes={}",
        serviceName,
        methodName,
        requestBytes == null ? -1 : requestBytes.length);
    TransportResponse response = nativeHandleMessage(serviceName, methodName, requestBytes);
    if (response == null) {
      logger.warn(
          "JNI transport returned null response: service={}, method={}", serviceName, methodName);
      throw new TransportException("Empty transport response");
    }
    byte[] responseBytes = response.getResponseBytes();
    logger.debug(
        "JNI transport response: service={}, method={}, code={}, responseBytes={}",
        serviceName,
        methodName,
        response.getCode(),
        responseBytes == null ? -1 : responseBytes.length);
    return response;
  }

  @Override
  public CoreFuture<TransportResponse> handleMessageAsync(
      String serviceName, String methodName, byte[] requestBytes) throws TransportException {
    NativeLibraryLoader.init();
    logger.debug(
        "JNI async submit: service={}, method={}, requestBytes={}",
        serviceName,
        methodName,
        requestBytes == null ? -1 : requestBytes.length);
    CompletableFuture<TransportResponse> future = new CompletableFuture<>();
    long handle = nativeHandleMessageAsync(serviceName, methodName, requestBytes, future);
    if (handle == 0) {
      throw new TransportException(
          "Failed to submit async message: service=" + serviceName + ", method=" + methodName);
    }
    return CoreFuture.raw(this, handle, future);
  }

  @SuppressWarnings("unused") // Invoked from native code in jdbc_bridge when a Tokio task finishes.
  static void onComplete(
      CompletableFuture<TransportResponse> future, int code, byte[] responseBytes) {
    if (responseBytes == null) {
      future.completeExceptionally(new TransportException("Empty transport response"));
      return;
    }
    logger.debug("JNI async complete: code={}", code);
    future.complete(new TransportResponse(code, responseBytes));
  }

  @Override
  public void cancel(long handle) {
    nativeCancel(handle);
  }

  private static native TransportResponse nativeHandleMessage(
      String serviceName, String methodName, byte[] requestBytes);

  private static native long nativeHandleMessageAsync(
      String serviceName,
      String methodName,
      byte[] requestBytes,
      CompletableFuture<TransportResponse> future);

  private static native void nativeCancel(long handle);
}
