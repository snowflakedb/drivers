import type { Binds } from '../query-result/binds.js';
import type { StatementCallback } from '../query-result/types.js';
import type { ConnectionOptions } from './ConnectionOptions.js';

// This should be called StatementOptions or ExecuteStatementOptions but we keep the name
// for backwards compatibility with old driver.
export interface StatementOption {
  /**
   * SQL text to run. Use `?` or `:1`, `:2`, ... as placeholders for the values in
   * {@link StatementOption.binds}.
   *
   * Several statements separated by `;` run as one query when the
   * `MULTI_STATEMENT_COUNT` parameter allows it. Move to the next result with
   * `statement.NextResult()`.
   */
  sqlText: string;

  /**
   * Called when the statement finishes, as `complete(err, statement, rows)`.
   *
   * - On success, `rows` has all rows of the result, shaped by `rowMode` and
   *   `fetchAsString`.
   * - On failure, `err` is the error and `rows` is `undefined`.
   * - When `streamResult` or `asyncExec` is `true`, `rows` is `undefined`.
   *
   * Without `complete`, the driver does not read the rows. Read them with
   * `statement.streamRows()`.
   */
  complete?: StatementCallback;

  /**
   * When `true`, the driver does not wait for the query to finish. `complete` is
   * called as soon as Snowflake accepts the query, and `statement.getQueryId()`
   * returns its ID.
   *
   * Read the result later with `connection.getResultsFromQueryId()` or
   * `connection.fetchResult()`, and check progress with
   * `connection.getQueryStatus()`. Errors of the query itself, for example a missing
   * table, are reported when the result is read.
   *
   * @default false
   */
  asyncExec?: boolean;

  /**
   * UUID used to resubmit a request. When omitted, the driver creates one, and
   * `statement.getRequestId()` returns it.
   *
   * Pass the request ID of an earlier statement to resubmit it safely, for example
   * after a network error. Snowflake currently handles a resubmit this way:
   * - on the same connection, the query does not run again, and the earlier result
   *   is returned;
   * - on another connection, the query runs again.
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-execute
   */
  requestId?: string;

  /**
   * When `true`, `complete` gets no rows. Read them with `statement.streamRows()`
   * instead. This keeps a large result out of memory.
   *
   * Overrides {@link ConnectionOptions.streamResult} for this statement.
   *
   * @default the connection `streamResult` (`false`)
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  streamResult?: ConnectionOptions['streamResult'];

  /**
   * Values for the placeholders in {@link StatementOption.sqlText}. The driver sends
   * them as bind parameters, so they are safe from SQL injection.
   *
   * - `?` takes the values in order.
   * - `:1`, `:2`, ... take the value at that position (`:1` is the first value).
   *
   * Pass one array of values to run the statement once, or an array of rows (one row
   * per inner array) to run a bulk `INSERT`.
   *
   * @example
   * connection.execute({
   *   sqlText: 'SELECT c1 FROM t WHERE c1 = ?',
   *   binds: [1],
   * });
   *
   * @example
   * connection.execute({
   *   sqlText: 'INSERT INTO t(c1, c2, c3) VALUES(?, ?, ?)',
   *   binds: [[1, 'string1', 2.0], [2, 'string2', 4.0]],
   * });
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-execute
   */
  binds?: Binds;

  /**
   * Data types returned as strings instead of their native JavaScript type, for
   * this statement. Replaces {@link ConnectionOptions.fetchAsString}, so `[]` turns
   * it off.
   *
   * @default the connection `fetchAsString` (`[]`)
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  fetchAsString?: ConnectionOptions['fetchAsString'];

  /**
   * Snowflake parameters for this statement, for example
   * `{ TIME_OUTPUT_FORMAT: 'HH24:MI:SS', QUERY_TAG: 'nightly' }`. They override the
   * session values for this statement only. Later statements use the session values.
   *
   * `QUERY_TAG` here overrides {@link ConnectionOptions.queryTag} for this
   * statement.
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-execute
   */
  parameters?: Record<string, unknown>;

  /**
   * Shape of the rows of this statement. Overrides
   * {@link ConnectionOptions.rowMode}, which describes each value.
   *
   * @default the connection `rowMode` (`'object'`)
   */
  rowMode?: ConnectionOptions['rowMode'];

  /**
   * Directory used to resolve relative local paths in PUT and GET, instead of the
   * process working directory. Absolute paths ignore it.
   */
  cwd?: string;

  /**
   * When `true`, Snowflake returns only the column metadata of the query, without
   * running it. `rows` is empty, and `statement.getColumns()` describes the result
   * columns.
   *
   * A multi-statement query fails with this option.
   *
   * @default false
   */
  describeOnly?: boolean;
}
