package net.snowflake.client.api.exception;

import lombok.AllArgsConstructor;
import lombok.Getter;

/**
 * Driver error codes. Each constant of the snowflake-jdbc 4.4.1 {@code ErrorCode} has the same
 * name, vendor code, SQLSTATE and message template here, except {@link #INVALID_CONNECT_STRING},
 * whose message omits the connection string. {@link #NATIVE_LIBRARY_LOAD_FAILED} exists only in
 * this driver.
 */
@Getter
@AllArgsConstructor
public enum ErrorCode {
  INTERNAL_ERROR(200001, "XX000", "JDBC driver internal error: {0}."),
  CONNECTION_ERROR(
      200002,
      "08001",
      "JDBC driver not able to connect to Snowflake. Error code: {0}, Message: {1}."),
  INTERRUPTED(200003, "57014", "JDBC driver Interrupt exception encountered."),
  COMPRESSION_TYPE_NOT_SUPPORTED(
      200004, "0A000", "Copy command does not support compression type {0}."),
  QUERY_CANCELED(200005, "57014", "JDBC driver: query has been canceled by user."),
  COMPRESSION_TYPE_NOT_KNOWN(
      200006, "0A000", "Copy command does not recognize compression type {0}."),
  FAIL_LIST_FILES(200007, "22000", "Error encountered when listing file: {0}."),
  FILE_NOT_FOUND(
      200008,
      "22000",
      "File not found.\nCause: specified file does not exist: {0}\nUsage: to specify files, use \"file://\" prefix followed by path to files. A path can be relative or absolute. Example: put file:///tmp/bla* @table."),
  FILE_IS_DIRECTORY(
      200009,
      "22000",
      "File not found.\nCause: specified file is a directory: {0}\nUsage: to specify files, use \"file://\" prefix followed by path to files. A path can be relative or absolute. Example: put file:///tmp/bla* @table."),
  DUPLICATE_CONNECTION_PROPERTY_SPECIFIED(
      200010, "22000", "Connection property specified more than once: {0}"),
  MISSING_USERNAME(200011, "28000", "Missing user name."),
  MISSING_PASSWORD(200012, "28000", "Missing password."),
  S3_OPERATION_ERROR(
      200013,
      "58000",
      "S3 operation failed: Operation={0}, Error type={1}, Error code={2}, Error message={3}, Request id={4}, Extended request id={5}"),
  MAX_RESULT_LIMIT_EXCEEDED(200014, "54000", "Maximum size for a query result has been exceeded."),
  NETWORK_ERROR(200015, "58030", "JDBC driver encountered communication error. Message: {0}."),
  IO_ERROR(200016, "58030", "JDBC driver encountered IO error. Message: {0}."),
  PATH_NOT_DIRECTORY(200017, "22000", "Download location is not a directory: {0}."),
  DATA_TYPE_NOT_SUPPORTED(200018, "0A000", "Data type not supported for binding: {0}."),
  CLIENT_SIDE_SORTING_NOT_SUPPORTED(
      200019,
      "0A000",
      "Client side sorting is not supported when the result is split into multiple chunks."),
  AWS_CLIENT_ERROR(200020, "58000", "AWS operation failed: Operation={0}, Error message={1}"),
  INVALID_SQL(200021, "03000", "Invalid SQL text: {0}"),
  BAD_RESPONSE(
      200022,
      "XX000",
      "Bad response received from server. Response body: {0}. Possible causes are network issues or server side internal errors."),
  ARRAY_BIND_MIXED_TYPES_NOT_SUPPORTED(
      200023,
      "0A000",
      "Array bind for values with mixed types not supported. Previous type: {0}, Current type: {1} at Column: {2}, Row: {3}."),
  STATEMENT_CLOSED(200024, null, "Statement is closed."),
  STATEMENT_ALREADY_RUNNING_QUERY(200025, "0A000", "Statement running a query already."),
  MISSING_SERVER_URL(200026, "28000", "Missing server URL."),
  TOO_MANY_SESSION_PARAMETERS(
      200027, "0A000", "Number of session parameters has exceeded the supported limit ({0})."),
  MISSING_CONNECTION_PROPERTY(200028, "28000", "Missing required connection property: {0}."),
  INVALID_CONNECTION_URL(200029, "28000", "Invalid connection URL: {0}."),
  DUPLICATE_STATEMENT_PARAMETER_SPECIFIED(
      200030, "22000", "Statement parameter specified more than once: {0}."),
  TOO_MANY_STATEMENT_PARAMETERS(
      200031, "0A000", "Number of statement parameters has exceeded the supported limit: ({0})."),
  COLUMN_DOES_NOT_EXIST(200032, "22000", "Invalid column index: {0}"),
  INVALID_PARAMETER_TYPE(200033, "22023", "Invalid parameter value type: {0}, expected type: {1}."),
  ROW_DOES_NOT_EXIST(200034, "22000", "Row not found."),
  FEATURE_UNSUPPORTED(200035, "0A000", "Feature unsupported: {0}."),
  INVALID_STATE(
      200036,
      "0A000",
      "Invalid state: {0}. A potential cause is closing of a connection when a query is still running."),
  RESULTSET_ALREADY_CLOSED(200037, "0A000", "Result set has been closed."),
  INVALID_VALUE_CONVERT(
      200038, null, "Cannot convert value in the driver from type:{0} to type:{1}, value={2}."),
  IDP_CONNECTION_ERROR(
      200039,
      "08001",
      "The specified authenticator is not accepted by your Snowflake account configuration.  Please contact your local system administrator to get the correct URL to use."),
  IDP_INCORRECT_DESTINATION(
      200040,
      "08001",
      "Identity provider configuration for the specified authenticator does not match with your Snowflake account configuration (destination URL mismatch).  Please contact your local system administrator."),
  CONNECTION_ESTABLISHED_WITH_DIFFERENT_PROP(
      200041,
      "01000",
      "Connection property value {0} is invalid. Value specified by user: {1}, returned by server: {2}."),
  UNSUPPORTED_STATEMENT_TYPE_IN_EXECUTION_API(
      200042, "0A000", "Statement ''{0}'' cannot be executed using current API."),
  STATEMENT_PREPARE_FAILURE(
      200043, "0A000", "Statement ''{0}'' prepare failed. Result set metadata is missing."),
  AZURE_SERVICE_ERROR(
      200044,
      "58000",
      "Azure storage operation failed: Operation={0}, Error code={1}, Status code={2}, Error message={3}, Extended error info={4}"),
  INVALID_OR_UNSUPPORTED_PRIVATE_KEY(
      200045, "42601", "Private key provided is invalid or not supported: {0}"),
  FAILED_TO_GENERATE_JWT(200046, "42601", "Failed to generate jwt token."),
  INVALID_PARAMETER_VALUE(200047, "22023", "Invalid parameter value {0} for parameter type {1}."),
  QUERY_FIRST_RESULT_NOT_RESULT_SET(
      200048,
      "01000",
      "Query executed successfully, but the first statement returned an update count (result set required)."),
  UPDATE_FIRST_RESULT_NOT_UPDATE_COUNT(
      200049,
      "01000",
      "Update executed successfully, but the first statement returned a result set (update count required)."),
  CHILD_RESULT_IDS_AND_TYPES_DIFFERENT_SIZES(
      200050,
      "XX000",
      "The number of child result ID's received ({0}) was different from the number of child statement types ({1})."),
  INVALID_PROXY_PROPERTIES(200051, "08000", null),
  CONNECTION_CLOSED(200052, "08003", "Connection has been closed."),
  NON_FATAL_ERROR(200053, "01000", "Non-Fatal incident: {0}."),
  NUMERIC_VALUE_OUT_OF_RANGE(
      200054, "22003", "Index value of {0} is out of bounds. Acceptable range: 1 to {1}."),
  NO_VALID_DATA(200055, "02000", "No valid metadata available for binding parameters."),
  INVALID_APP_NAME(
      200056,
      "22023",
      "Invalid application name of {1}. Name must start with a letter and contain no special characters."),
  EXECUTE_BATCH_INTEGER_OVERFLOW(
      200058,
      "22003",
      "Value is too large to be stored as integer at batch index {0}. Use executeLargeBatch() instead."),
  INVALID_CONNECT_STRING(200059, "08000", "Connection string is invalid. Unable to parse."),
  INVALID_OKTA_USERNAME(200060, "08000", null),
  GCP_SERVICE_ERROR(
      200061,
      "58000",
      "GCS operation failed: Operation={0}, Error code={1}, Message={2}, Reason={3}"),
  AUTHENTICATOR_REQUEST_TIMEOUT(200062, "08000", "Authentication timed out."),
  INVALID_STRUCT_DATA(
      200063, "22000", "Invalid data - Cannot be parsed and converted to structured type."),
  DISABLEOCSP_INSECUREMODE_VALUE_MISMATCH(
      200064, "22023", "The values for 'disableOCSPChecks' and 'insecureMode' must be identical."),
  TOO_MANY_FILES_TO_DOWNLOAD_AS_STREAM(200065, "22000", "Too many files to download as stream"),
  FILE_OPERATION_UPLOAD_ERROR(
      200066, "XX000", "JDBC driver file operation error while performing stage upload."),
  FILE_OPERATION_DOWNLOAD_ERROR(
      200067, "XX000", "JDBC driver file operation error while performing stage download."),
  OAUTH_AUTHORIZATION_CODE_FLOW_ERROR(
      200068, "08000", "Error during OAuth Authorization Code authentication: {0}"),
  OAUTH_CLIENT_CREDENTIALS_FLOW_ERROR(
      200069, "08000", "Error during OAuth Client Credentials authentication: {0}"),
  OAUTH_REFRESH_TOKEN_FLOW_ERROR(
      200070, "08000", "Error during obtaining OAuth access token using refresh token: {0}"),
  WORKLOAD_IDENTITY_FLOW_ERROR(
      200071, "08000", "Error during Workload Identity authentication: {0}"),
  OKTA_MFA_NOT_SUPPORTED(
      200072,
      "0A000",
      "MFA enabled in Okta is not supported with this authenticator type. Please use 'externalbrowser' instead or a different authentication method."),
  UNKNOWN_CERT_REVOCATION_CHECK_MODE(200073, "22023", "Invalid certificate revocation mode: {0}."),
  BOTH_OCSP_AND_CERT_REVOCATION_CHECK(
      200074,
      "0A000",
      "OCSP and certificate revocation mode checks cannot be enabled at the same time."),
  INVALID_TLS_VERSION(200075, "22023", "Invalid TLS version configuration: {0}."),
  FILE_TRANSFER_ERROR(253000, "58000", "Error during file transfer: {0}"),
  DOWNLOAD_ERROR(253002, "58000", "Error during file download to stage: {0}"),
  UPLOAD_ERROR(253003, "58000", "Error during file upload to stage: {0}"),
  OCSP_GENERAL_ERROR(254000, "XX000", "Error during OCSP validation: {0}"),
  HTTP_GENERAL_ERROR(290000, "XX000", "Error during HTTP request: {0}"),

  NATIVE_LIBRARY_LOAD_FAILED(200900, "08001", null);

  private final Integer messageCode;
  private final String sqlState;
  private final String messageTemplate;

  @Override
  public String toString() {
    return "ErrorCode{" + "messageCode=" + messageCode + ", sqlState=" + sqlState + '}';
  }
}
