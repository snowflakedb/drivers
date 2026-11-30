package net.snowflake.client.api.exception;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;

import java.util.stream.Stream;
import net.snowflake.jdbc.utils.SkipNewDriver;
import net.snowflake.jdbc.utils.SkipOldDriver;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.CsvSource;
import org.junit.jupiter.params.provider.MethodSource;

public class ErrorCodeTest {

  static Stream<Arguments> legacyErrorCodes() {
    return Stream.of(
        Arguments.of("INTERNAL_ERROR", 200001, "XX000"),
        Arguments.of("CONNECTION_ERROR", 200002, "08001"),
        Arguments.of("INTERRUPTED", 200003, "57014"),
        Arguments.of("COMPRESSION_TYPE_NOT_SUPPORTED", 200004, "0A000"),
        Arguments.of("QUERY_CANCELED", 200005, "57014"),
        Arguments.of("COMPRESSION_TYPE_NOT_KNOWN", 200006, "0A000"),
        Arguments.of("FAIL_LIST_FILES", 200007, "22000"),
        Arguments.of("FILE_NOT_FOUND", 200008, "22000"),
        Arguments.of("FILE_IS_DIRECTORY", 200009, "22000"),
        Arguments.of("DUPLICATE_CONNECTION_PROPERTY_SPECIFIED", 200010, "22000"),
        Arguments.of("MISSING_USERNAME", 200011, "28000"),
        Arguments.of("MISSING_PASSWORD", 200012, "28000"),
        Arguments.of("S3_OPERATION_ERROR", 200013, "58000"),
        Arguments.of("MAX_RESULT_LIMIT_EXCEEDED", 200014, "54000"),
        Arguments.of("NETWORK_ERROR", 200015, "58030"),
        Arguments.of("IO_ERROR", 200016, "58030"),
        Arguments.of("PATH_NOT_DIRECTORY", 200017, "22000"),
        Arguments.of("DATA_TYPE_NOT_SUPPORTED", 200018, "0A000"),
        Arguments.of("CLIENT_SIDE_SORTING_NOT_SUPPORTED", 200019, "0A000"),
        Arguments.of("AWS_CLIENT_ERROR", 200020, "58000"),
        Arguments.of("INVALID_SQL", 200021, "03000"),
        Arguments.of("BAD_RESPONSE", 200022, "XX000"),
        Arguments.of("ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED", 200023, "0A000"),
        Arguments.of("STATEMENT_ALREADY_RUNNING_QUERY", 200025, "0A000"),
        Arguments.of("MISSING_SERVER_URL", 200026, "28000"),
        Arguments.of("TOO_MANY_SESSION_PARAMETERS", 200027, "0A000"),
        Arguments.of("MISSING_CONNECTION_PROPERTY", 200028, "28000"),
        Arguments.of("INVALID_CONNECTION_URL", 200029, "28000"),
        Arguments.of("DUPLICATE_STATEMENT_PARAMETER_SPECIFIED", 200030, "22000"),
        Arguments.of("TOO_MANY_STATEMENT_PARAMETERS", 200031, "0A000"),
        Arguments.of("COLUMN_DOES_NOT_EXIST", 200032, "22000"),
        Arguments.of("INVALID_PARAMETER_TYPE", 200033, "22023"),
        Arguments.of("ROW_DOES_NOT_EXIST", 200034, "22000"),
        Arguments.of("FEATURE_UNSUPPORTED", 200035, "0A000"),
        Arguments.of("INVALID_STATE", 200036, "0A000"),
        Arguments.of("RESULTSET_ALREADY_CLOSED", 200037, "0A000"),
        Arguments.of("IDP_CONNECTION_ERROR", 200039, "08001"),
        Arguments.of("IDP_INCORRECT_DESTINATION", 200040, "08001"),
        Arguments.of("CONNECTION_ESTABLISHED_WITH_DIFFERENT_PROP", 200041, "01000"),
        Arguments.of("UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API", 200042, "0A000"),
        Arguments.of("STATEMENT_PREPARE_FAILURE", 200043, "0A000"),
        Arguments.of("AZURE_SERVICE_ERROR", 200044, "58000"),
        Arguments.of("INVALID_OR_UNSUPPORTED_PRIVATE_KEY", 200045, "42601"),
        Arguments.of("FAILED_TO_GENERATE_JWT", 200046, "42601"),
        Arguments.of("INVALID_PARAMETER_VALUE", 200047, "22023"),
        Arguments.of("QUERY_FIRST_RESULT_NOT_RESULT_SET", 200048, "01000"),
        Arguments.of("UPDATE_FIRST_RESULT_NOT_UPDATE_COUNT", 200049, "01000"),
        Arguments.of("CHILD_RESULT_IDS_AND_TYPES_DIFFERENT_SIZES", 200050, "XX000"),
        Arguments.of("INVALID_PROXY_PROPERTIES", 200051, "08000"),
        Arguments.of("CONNECTION_CLOSED", 200052, "08003"),
        Arguments.of("NON_FATAL_ERROR", 200053, "01000"),
        Arguments.of("NUMERIC_VALUE_OUT_OF_RANGE", 200054, "22003"),
        Arguments.of("NO_VALID_DATA", 200055, "02000"),
        Arguments.of("INVALID_APP_NAME", 200056, "22023"),
        Arguments.of("EXECUTE_BATCH_INTEGER_OVERFLOW", 200058, "22003"),
        Arguments.of("INVALID_CONNECT_STRING", 200059, "08000"),
        Arguments.of("INVALID_OKTA_USERNAME", 200060, "08000"),
        Arguments.of("GCP_SERVICE_ERROR", 200061, "58000"),
        Arguments.of("AUTHENTICATOR_REQUEST_TIMEOUT", 200062, "08000"),
        Arguments.of("INVALID_STRUCT_DATA", 200063, "22000"),
        Arguments.of("DISABLEOCSP_INSECUREMODE_VALUE_MISMATCH", 200064, "22023"),
        Arguments.of("TOO_MANY_FILES_TO_DOWNLOAD_AS_STREAM", 200065, "22000"),
        Arguments.of("FILE_OPERATION_UPLOAD_ERROR", 200066, "XX000"),
        Arguments.of("FILE_OPERATION_DOWNLOAD_ERROR", 200067, "XX000"),
        Arguments.of("OAUTH_AUTHORIZATION_CODE_FLOW_ERROR", 200068, "08000"),
        Arguments.of("OAUTH_CLIENT_CREDENTIALS_FLOW_ERROR", 200069, "08000"),
        Arguments.of("OAUTH_REFRESH_TOKEN_FLOW_ERROR", 200070, "08000"),
        Arguments.of("WORKLOAD_IDENTITY_FLOW_ERROR", 200071, "08000"),
        Arguments.of("OKTA_MFA_NOT_SUPPORTED", 200072, "0A000"),
        Arguments.of("UNKNOWN_CERT_REVOCATION_CHECK_MODE", 200073, "22023"),
        Arguments.of("BOTH_OCSP_AND_CERT_REVOCATION_CHECK", 200074, "0A000"),
        Arguments.of("INVALID_TLS_VERSION", 200075, "22023"),
        Arguments.of("FILE_TRANSFER_ERROR", 253000, "58000"),
        Arguments.of("DOWNLOAD_ERROR", 253002, "58000"),
        Arguments.of("UPLOAD_ERROR", 253003, "58000"),
        Arguments.of("OCSP_GENERAL_ERROR", 254000, "XX000"),
        Arguments.of("HTTP_GENERAL_ERROR", 290000, "XX000"));
  }

  @ParameterizedTest(name = "shouldExpose {0} with code {1} and SQLSTATE {2}")
  @MethodSource("legacyErrorCodes")
  public void shouldExposeLegacyVendorCodeAndSqlState(
      String name, int messageCode, String sqlState) {
    ErrorCode errorCode = ErrorCode.valueOf(name);

    assertEquals(messageCode, errorCode.getMessageCode().intValue());
    assertEquals(sqlState, errorCode.getSqlState());
  }

  @ParameterizedTest(name = "shouldExpose {0} with code {1}")
  @CsvSource({"STATEMENT_CLOSED, 200024", "INVALID_VALUE_CONVERT, 200038"})
  @SkipNewDriver("BD#closed-statement-and-value-conversion-errors-carry-no-sqlstate")
  public void shouldExposeFeatureNotSupportedSqlStateInLegacyDriver(String name, int messageCode) {
    ErrorCode errorCode = ErrorCode.valueOf(name);

    assertEquals(messageCode, errorCode.getMessageCode().intValue());
    assertEquals("0A000", errorCode.getSqlState());
  }

  @ParameterizedTest(name = "shouldExpose {0} with code {1} and no SQLSTATE")
  @CsvSource({"STATEMENT_CLOSED, 200024", "INVALID_VALUE_CONVERT, 200038"})
  @SkipOldDriver("BD#closed-statement-and-value-conversion-errors-carry-no-sqlstate")
  public void shouldExposeNoSqlStateWhereLegacyDriverReportsFeatureNotSupported(
      String name, int messageCode) {
    ErrorCode errorCode = ErrorCode.valueOf(name);

    assertEquals(messageCode, errorCode.getMessageCode().intValue());
    assertNull(errorCode.getSqlState());
  }
}
