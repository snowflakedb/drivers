import type { StatementCallback } from '../query-result/types.js';
import type { ConnectionOptions } from './ConnectionOptions.js';

export interface FetchResultOptions {
  /**
   * Query ID of an earlier statement, for example from `statement.getQueryId()`.
   */
  queryId: string;

  /**
   * Called when the result is read, as `complete(err, statement, rows)`.
   *
   * - On success, `rows` has all rows of the result, shaped by `rowMode` and
   *   `fetchAsString`.
   * - On failure, `err` is the error and `rows` is `undefined`.
   * - When `streamResult` is `true`, `rows` is `undefined`.
   *
   * Without `complete`, the driver does not read the rows. Read them with
   * `statement.streamRows()`.
   */
  complete?: StatementCallback;

  /**
   * When `true`, `complete` gets no rows. Read them with `statement.streamRows()`
   * instead. This keeps a large result out of memory.
   *
   * Overrides {@link ConnectionOptions.streamResult} for this call.
   *
   * @default the connection `streamResult` (`false`)
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  streamResult?: ConnectionOptions['streamResult'];

  /**
   * Data types returned as strings instead of their native JavaScript type, for
   * this call. Replaces {@link ConnectionOptions.fetchAsString}, so `[]` turns it
   * off.
   *
   * @default the connection `fetchAsString` (`[]`)
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  fetchAsString?: ConnectionOptions['fetchAsString'];

  /**
   * Shape of the rows of this result. Overrides {@link ConnectionOptions.rowMode},
   * which describes each value.
   *
   * @default the connection `rowMode` (`'object'`)
   */
  rowMode?: ConnectionOptions['rowMode'];
}
