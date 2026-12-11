package net.snowflake.client.internal.api.implementation.exception;

import java.util.Collections;
import java.util.EnumMap;
import java.util.HashMap;
import java.util.Map;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.DriverException;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.ErrorKind;
import net.snowflake.client.internal.unicore.protobuf_gen.DatabaseDriverV1.IoClass;

/**
 * Maps a core {@link ErrorKind} onto a legacy JDBC {@link ErrorCode} when the payload does not
 * already carry a vendor code or SQLSTATE. {@code ERROR_KIND_IO} uses {@link IoClass}; an I/O
 * failure with no class stays unmapped. {@code ERROR_KIND_MISSING_PARAMETER} is mapped only for the
 * parameters in {@link #MISSING_PARAMETER_TO_ERROR_CODE}; any other missing parameter, including an
 * absent auto-configuration profile, stays unmapped.
 */
final class ErrorKindMapper {

  /**
   * snowflake-jdbc reports SQLSTATE {@code 08001} for every GS {@code success: false} login
   * rejection. Core may send {@code 28000} for credential-rejection codes or omit SQLSTATE for
   * other login codes such as {@code 390191}.
   */
  static final String LOGIN_REJECTION_SQL_STATE = "08001";

  private static final Map<ErrorKind, ErrorCode> KIND_TO_ERROR_CODE;

  static {
    EnumMap<ErrorKind, ErrorCode> mapped = new EnumMap<ErrorKind, ErrorCode>(ErrorKind.class);
    mapped.put(ErrorKind.ERROR_KIND_LOCAL_FILE_NOT_FOUND, ErrorCode.FILE_NOT_FOUND);
    mapped.put(ErrorKind.ERROR_KIND_REMOTE_FILE_NOT_FOUND, ErrorCode.FILE_NOT_FOUND);
    mapped.put(
        ErrorKind.ERROR_KIND_AMBIGUOUS_REMOTE_FILE, ErrorCode.TOO_MANY_FILES_TO_DOWNLOAD_AS_STREAM);
    mapped.put(
        ErrorKind.ERROR_KIND_UNSUPPORTED_COMPRESSION, ErrorCode.COMPRESSION_TYPE_NOT_SUPPORTED);
    mapped.put(ErrorKind.ERROR_KIND_CANCELLED, ErrorCode.QUERY_CANCELED);
    KIND_TO_ERROR_CODE = Collections.unmodifiableMap(mapped);
  }

  /** Keyed by the core parameter name, which is lower case. */
  private static final Map<String, ErrorCode> MISSING_PARAMETER_TO_ERROR_CODE;

  static {
    Map<String, ErrorCode> mapped = new HashMap<String, ErrorCode>();
    mapped.put("user", ErrorCode.MISSING_USERNAME);
    mapped.put("password", ErrorCode.MISSING_PASSWORD);
    MISSING_PARAMETER_TO_ERROR_CODE = Collections.unmodifiableMap(mapped);
  }

  private ErrorKindMapper() {}

  static int vendorCode(DriverException error) {
    if (error.hasVendorCode()) {
      return error.getVendorCode();
    }
    ErrorCode fallback = toErrorCode(error);
    return fallback != null ? fallback.getMessageCode() : 0;
  }

  static String sqlState(DriverException error) {
    if (error.getKind() == ErrorKind.ERROR_KIND_LOGIN_ERROR) {
      return LOGIN_REJECTION_SQL_STATE;
    }
    if (error.hasSqlState()) {
      return error.getSqlState();
    }
    ErrorCode fallback = toErrorCode(error);
    return fallback != null ? fallback.getSqlState() : null;
  }

  static ErrorCode toErrorCode(DriverException error) {
    if (error.getKind() == ErrorKind.ERROR_KIND_IO) {
      return fromIoClass(error);
    }
    if (error.getKind() == ErrorKind.ERROR_KIND_MISSING_PARAMETER) {
      return MISSING_PARAMETER_TO_ERROR_CODE.get(error.getParameter());
    }
    return KIND_TO_ERROR_CODE.get(error.getKind());
  }

  private static ErrorCode fromIoClass(DriverException error) {
    if (!error.hasIoClass()) {
      return null;
    }
    switch (error.getIoClass()) {
      case IO_CLASS_FILE_UPLOAD:
        return ErrorCode.FILE_OPERATION_UPLOAD_ERROR;
      case IO_CLASS_FILE_DOWNLOAD:
        return ErrorCode.FILE_OPERATION_DOWNLOAD_ERROR;
      case IO_CLASS_NETWORK:
        return ErrorCode.NETWORK_ERROR;
      case IO_CLASS_NO_SPACE_LEFT:
      case IO_CLASS_GENERIC:
        return ErrorCode.IO_ERROR;
      default:
        return null;
    }
  }
}
