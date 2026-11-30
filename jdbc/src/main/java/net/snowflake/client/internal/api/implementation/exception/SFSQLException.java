package net.snowflake.client.internal.api.implementation.exception;

import java.sql.SQLException;
import lombok.Getter;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.exception.SnowflakeSQLException;

/**
 * Carrier for an exact {@link SnowflakeSQLException}, preserving the {@code (errorCode, message,
 * cause)} arguments so the mapper can rebuild it byte-identically.
 *
 * <p>The message is either verbatim (constructors) or rendered through the {@link ErrorCode} {@code
 * MessageFormat} template via {@link #fromErrorCode(ErrorCode, Object...)} (the path formerly on
 * {@code SFException}); a {@code null} template (e.g. {@link ErrorCode#INVALID_PROXY_PROPERTIES})
 * falls back to {@code "CODE: [args]"}. The {@code errorCode} branch of {@link #toSQLException()}
 * keeps the cause when the carrier was constructed with one; otherwise it matches the no-cause
 * {@code ErrorCode} constructor.
 */
@Getter
public class SFSQLException extends SnowflakeSQLExceptionCarrier {
  private static final long serialVersionUID = 1L;

  private final ErrorCode errorCode;

  /**
   * An already-formed {@link SQLException} to re-surface unchanged (see {@link #surfacing}); {@code
   * null} for carriers that {@link #toSQLException()} rebuilds from {@code (errorCode, message,
   * cause)}.
   */
  private final SQLException surfaced;

  public SFSQLException(String message) {
    super(message);
    this.errorCode = null;
    this.surfaced = null;
  }

  public SFSQLException(String message, Throwable cause) {
    super(message, cause);
    this.errorCode = null;
    this.surfaced = null;
  }

  public SFSQLException(ErrorCode errorCode, String message) {
    super(message);
    this.errorCode = errorCode;
    this.surfaced = null;
  }

  public SFSQLException(ErrorCode errorCode, String message, Throwable cause) {
    super(message, cause);
    this.errorCode = errorCode;
    this.surfaced = null;
  }

  private SFSQLException(SQLException surfaced) {
    super(surfaced.getMessage(), surfaced);
    this.errorCode = null;
    this.surfaced = surfaced;
  }

  /**
   * Carrier that re-surfaces an already-formed {@link SQLException} unchanged when it crosses this
   * impl's decorator boundary. Used to rethrow a checked exception caught from an already-decorated
   * delegate (e.g. a pooled physical connection) without losing its vendor code, SQL state, cause,
   * or query id — a plain {@code new SFSQLException(message, cause)} would rebuild it with vendor
   * code 0.
   */
  public static SFSQLException surfacing(SQLException surfaced) {
    return new SFSQLException(surfaced);
  }

  /**
   * Legacy {@code downloadStream} parity: a missing remote file surfaces as NO_DATA ({@code 02000})
   * with vendor {@link ErrorCode#FILE_NOT_FOUND}, not FILE_NOT_FOUND's own {@code 22000}. The
   * override lives at the {@code downloadStream} throw site rather than in {@code ErrorKindMapper},
   * so SQL GET keeps {@code 22000} for the same core status.
   */
  public static SFSQLException remoteFileNotFound(String fileName, Throwable cause) {
    return surfacing(
        new SnowflakeSQLException(
            "File not found: " + fileName,
            "02000",
            ErrorCode.FILE_NOT_FOUND.getMessageCode(),
            cause,
            null));
  }

  /**
   * Legacy {@code downloadStream} parity: a request that matches more than one stage file surfaces
   * as NO_DATA ({@code 02000}) with vendor {@link ErrorCode#TOO_MANY_FILES_TO_DOWNLOAD_AS_STREAM},
   * not that constant's own {@code 22000}. The cause's message lists the matching files.
   */
  public static SFSQLException tooManyFilesToDownloadAsStream(Throwable cause) {
    ErrorCode errorCode = ErrorCode.TOO_MANY_FILES_TO_DOWNLOAD_AS_STREAM;
    return surfacing(
        new SnowflakeSQLException(
            ErrorMessageRenderer.render(errorCode),
            "02000",
            errorCode.getMessageCode(),
            cause,
            null));
  }

  /** Renders the message through the {@link ErrorCode} template (with null-template fallback). */
  public static SFSQLException fromErrorCode(ErrorCode errorCode, Object... params) {
    return new SFSQLException(errorCode, ErrorMessageRenderer.render(errorCode, params));
  }

  /** Same rendering as {@link #fromErrorCode(ErrorCode, Object...)}, keeping {@code cause}. */
  public static SFSQLException fromErrorCode(
      ErrorCode errorCode, Throwable cause, Object... params) {
    return new SFSQLException(errorCode, ErrorMessageRenderer.render(errorCode, params), cause);
  }

  @Override
  public SQLException toSQLException() {
    if (surfaced != null) {
      return surfaced;
    }
    if (errorCode != null) {
      if (getCause() != null) {
        return new SnowflakeSQLException(
            getMessage(),
            errorCode.getSqlState(),
            errorCode.getMessageCode(),
            getCause(),
            getQueryId());
      }
      return new SnowflakeSQLException(errorCode, getMessage(), getQueryId());
    }
    if (getCause() != null || getQueryId() != null) {
      return new SnowflakeSQLException(getMessage(), getCause(), getQueryId());
    }
    return new SnowflakeSQLException(getMessage());
  }
}
