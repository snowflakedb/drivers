import type ErrorCode from '../constants/ErrorCode.js';

export interface SnowflakeError extends Error {
  /**
   * The kind of error.
   *
   * Errors that the driver creates have one of these names:
   * - `'OperationFailedError'` - Snowflake rejected the query or the login.
   * - `'InvalidParameterError'` - an argument or a connection option is missing or wrong.
   *   The message lists all of them.
   * - `'NetworkError'` - the driver couldn't reach Snowflake, or the cloud storage that holds
   *   a query result.
   * - `'RequestFailedError'` - Snowflake or the cloud storage answered with an HTTP error.
   * - `'ClientError'` - you called a method at the wrong time, for example `connect()` twice,
   *   or `execute()` before the connection is ready.
   *
   * Other errors keep their own name, for example `'Error'`.
   */
  name: string;

  /**
   * A description of what went wrong. The text can change between releases, so check `name`
   * and `code` instead of the message.
   */
  message: string;

  /**
   * The error code, when the error has one:
   * - a string for errors from Snowflake, for example `'002003'`.
   * - a number from {@link ErrorCode} for errors that the driver finds itself.
   */
  code?: string | ErrorCode;

  /**
   * The SQLSTATE of the error: a code of 5 characters from the SQL standard, which Snowflake
   * extends with its own values. The first 2 characters are the class of the error,
   * for example `'08'` for connection errors.
   *
   * For example, it is `'28000'` when the login has wrong credentials,
   * or `'57014'` when the query was canceled.
   *
   * @see https://docs.snowflake.com/en/developer-guide/snowflake-scripting/exceptions
   */
  sqlState?: string;

  /**
   * The original error that this error wraps, for example the network failure behind a
   * `NetworkError` or the failed HTTP request behind a `RequestFailedError`.
   * It is a plain `Error`, so its `message` is the only part with details.
   */
  cause?: Error;

  /**
   * `true` when the connection can't be used anymore, so you have to create a new one.
   * Every later call on the connection fails, and `isUp()` returns `false`.
   *
   * The driver sets it when:
   * - `connect()` fails, or is called on a connection that can't be used anymore.
   * - Snowflake ends the session, for example when the master token expires.
   * - you use a connection that was destroyed or whose login failed.
   *
   * Otherwise it is not set.
   */
  isFatal?: boolean;

  /**
   * Extra details about the HTTP response, such as the status code.
   * Set only when `name` is `'RequestFailedError'`.
   *
   * It has no response body, because the body can contain secrets that could end up in logs.
   * To see the full response, send the traffic through a proxy and inspect it there.
   */
  response?: { statusCode: number; statusText: string };
}
