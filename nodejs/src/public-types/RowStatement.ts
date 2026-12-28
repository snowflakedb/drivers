import type { Readable } from 'node:stream';
import type * as CoreBinary from '../core/binary-types.generated.js';
import type { StatementCallback } from '../query-result/types.js';
import type { Column } from './Column.js';
import type { ConnectionOptions } from './ConnectionOptions.js';

export type StatementStatus = CoreBinary.StatementStatus;

export type SessionState = CoreBinary.SessionState;

export interface StreamOptions {
  // TODO: BD#155
  start?: number;
  end?: number;

  /**
   * Data types returned as strings instead of their native JavaScript type, for
   * this stream. Replaces the `fetchAsString` of the statement and the connection,
   * so `[]` turns it off.
   *
   * @default the statement `fetchAsString`, or the connection one (`[]`)
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  fetchAsString?: ConnectionOptions['fetchAsString'];
}

export interface RowStatement {
  /**
   * SQL text of this statement, with bind placeholders left as written.
   *
   * - Single statement: the `sqlText` passed to `execute()`, unchanged.
   * - Multi-statement: the current `;`-separated segment. Advances with
   *   {@link RowStatement.NextResult}.
   *
   * `undefined` when the statement came from `fetchResult()` or
   * `getResultsFromQueryId()`.
   */
  getSqlText(): string | undefined;

  /**
   * Status of this statement:
   * - `fetching` while the query runs;
   * - `complete` after the query succeeds or fails.
   */
  getStatus(): StatementStatus;

  /**
   * Columns of the current result.
   *
   * `undefined` while the query runs, after it fails, and for `asyncExec` queries.
   */
  getColumns(): Column[] | undefined;

  /**
   * Column of the current result with the given name or 0-based index.
   * When several columns have the same name, it returns the first one.
   *
   * `undefined` when no column matches, while the query runs, after it fails, and
   * for `asyncExec` queries.
   */
  getColumn(columnIdentifier: string | number): Column | undefined;

  /**
   * Number of rows in the current result.
   *
   * `undefined` while the query runs, after it fails, and for `asyncExec` queries.
   */
  getNumRows(): number | undefined;

  /**
   * Number of rows that an `INSERT`, `UPDATE`, `DELETE`, `MERGE` or
   * `COPY INTO <table>` statement changed or loaded. `-1` for other statements.
   *
   * `undefined` while the query runs, after it fails, and for `asyncExec` queries.
   */
  getNumUpdatedRows(): number | undefined;

  /**
   * Database, schema, warehouse and role of the session right after this query.
   *
   * `undefined` while the query runs, after it fails, and for `asyncExec` queries.
   */
  getSessionState(): SessionState | undefined;

  /**
   * Request ID sent to Snowflake with this query: the `requestId` option of
   * `execute()`, or a random UUID. Set as soon as `execute()` returns.
   *
   * `undefined` for statements created by `fetchResult()` or `getResultsFromQueryId()`,
   * which read the result of an earlier query and send no request ID.
   */
  getRequestId(): string | undefined;

  /**
   * Query ID that Snowflake gave to this statement.
   * Set when Snowflake answers with ID (even if the query is still polling),
   * kept after `complete` callback is called, even when the query failed.
   *
   * `undefined` before Snowflake answers and when Snowflake did not answer, for
   * example after a network error.
   */
  getQueryId(): string | undefined;

  /**
   * Cancels the query of this statement on Snowflake, if it is still running.
   *
   * - While `execute()` waits for the result, the `complete` callback gets an error
   *   with code `000604`.
   * - For an `asyncExec` query, `complete` was already called and is not called
   *   again.
   * - On a query that has already finished, it does nothing, and the statement
   *   keeps its result.
   */
  cancel(callback?: StatementCallback): void;

  /**
   * Streams the rows of the current result. Each item of the stream is one row,
   * in the shape set by `rowMode`.
   *
   * When a `complete` callback is passed, needs `streamResult: true`, set on the
   * connection or on the statement. Without it, `complete` gets the full result
   * instead, and this method throws a `ClientError`. Without a `complete`
   * callback, `streamResult` is not needed.
   *
   * The stream waits for the query to finish. For a multi-statement query, call
   * this method again after {@link RowStatement.NextResult} to stream the next
   * result.
   *
   * `options.fetchAsString` sets the data types returned as strings, for this
   * stream only. Without it, the stream uses the `fetchAsString` of the statement
   * or the connection.
   *
   * The connection option `rowStreamHighWaterMark` sets how many rows the stream
   * buffers.
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  streamRows(options?: StreamOptions): Readable;

  /**
   * Whether a multi-statement query has more results. `false` for a single
   * statement. {@link RowStatement.NextResult} moves to the next one.
   */
  hasNext(): boolean;

  /**
   * Moves to the next result of a multi-statement query. The `complete` callback
   * passed to `execute()` is called again with this statement, and with the rows
   * of the next result unless `streamResult` is `true`.
   *
   * When the query succeeded and {@link RowStatement.hasNext} is `false`, it does
   * nothing: `complete` is not called and the statement keeps its current result.
   *
   * Errors are passed to `complete`:
   * - The query failed: `complete` gets the same error again.
   * - Loading the next result from Snowflake failed: `complete` gets that error.
   */
  NextResult(): void;
}
