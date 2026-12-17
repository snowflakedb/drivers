import { Readable } from 'node:stream';
import type {
  CoreConnectionInstance,
  CoreRowStreamInstance,
  CoreStatementInstance,
} from '../core/index.js';
import { tryWithErrorReporter } from '../error.js';
import { logger } from '../logging/index.js';
import { createRowFormatter, type RowFormatter } from './cell-mapping.js';
import { shouldRenameDuplicateColumns, type RowOptions } from './types.js';

const precisionLossWarning = (queryId: string, columnIndex: number) =>
  `
Query ${queryId}: Query result precision loss detected when converting a value in column at index ${columnIndex} to a JavaScript Number.

Fetch as string or BigInt instead:
https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume#fetching-integer-data-types-as-bigint
https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume#fetching-data-types-as-strings

This will throw an error in future driver versions.
`.trim();

function createPrecisionLossHandler(
  connection: CoreConnectionInstance,
  queryId: string,
): (columnIndex: number) => void {
  // the handler fires per affected value, but its telemetry event is sent once per stream
  let reported = false;
  return (columnIndex) => {
    logger.warn(precisionLossWarning(queryId, columnIndex));
    if (reported) {
      return;
    }
    reported = true;
    // telemetry is best-effort: a failed send does not reject into the user's process
    connection
      .sendTelemetryEvent('selecting_with_precision_loss', queryId)
      .catch((err: Error) =>
        logger.debug(`Failed to send selecting_with_precision_loss telemetry: ${err}`),
      );
  };
}

// Reads and formats rows from one native row stream. Call `loadNextBatch()` first
// (it opens the stream on the first call; `true` guarantees at least one row):
// - Streaming (`createRowStream`): pull rows one by one with `nextRow()` until it
//   returns `null`, then refill with `loadNextBatch()`.
// - Collecting the full result (`collectRows`): call `drainBatch()` after each
//   `loadNextBatch()` to deliver the whole batch in one native call instead of
//   crossing the FFI boundary per row.
class RowReader {
  readonly #connection: CoreConnectionInstance;
  readonly #rowStream: CoreRowStreamInstance;
  readonly #rowOptions: RowOptions;
  #opened: { formatRow: RowFormatter; onPrecisionLoss: (columnIndex: number) => void } | null =
    null;

  constructor(
    connection: CoreConnectionInstance,
    coreStatement: CoreStatementInstance,
    rowOptions: RowOptions,
  ) {
    this.#connection = connection;
    this.#rowStream = coreStatement.createRowStream();
    this.#rowOptions = rowOptions;
  }

  async loadNextBatch(): Promise<boolean> {
    if (this.#opened === null) {
      const metadata = await this.#rowStream.open(
        shouldRenameDuplicateColumns(this.#rowOptions.rowMode),
      );
      if (!metadata) {
        return false;
      }
      this.#opened = {
        formatRow: createRowFormatter({ columns: metadata.columns, rowOptions: this.#rowOptions }),
        onPrecisionLoss: createPrecisionLossHandler(this.#connection, metadata.queryId),
      };
    }
    return this.#rowStream.fetchNextBatch(this.#rowOptions);
  }

  nextRow(): unknown {
    if (this.#opened === null) {
      return null;
    }
    const { formatRow, onPrecisionLoss } = this.#opened;
    const row = this.#rowStream.getNextRow(onPrecisionLoss);
    return row === null
      ? null
      : tryWithErrorReporter(this.#connection, 'data_conversion', () => formatRow(row));
  }

  drainBatch(): unknown[] {
    if (this.#opened === null) {
      return [];
    }
    const { formatRow, onPrecisionLoss } = this.#opened;
    const rows = this.#rowStream.drainBatch(onPrecisionLoss);
    return tryWithErrorReporter(this.#connection, 'data_conversion', () => rows.map(formatRow));
  }

  close(): void {
    this.#rowStream.close();
  }
}

export async function collectRows(
  connection: CoreConnectionInstance,
  coreStatement: CoreStatementInstance,
  rowOptions: RowOptions,
): Promise<unknown[]> {
  const reader = new RowReader(connection, coreStatement, rowOptions);
  try {
    const rows: unknown[] = [];
    while (await reader.loadNextBatch()) {
      for (const row of reader.drainBatch()) {
        rows.push(row);
      }
    }
    return rows;
  } finally {
    reader.close();
  }
}

export function createRowStream(
  connection: CoreConnectionInstance,
  coreStatement: CoreStatementInstance,
  rowOptions: RowOptions,
): Readable {
  const reader = new RowReader(connection, coreStatement, rowOptions);

  return new Readable({
    objectMode: true,
    highWaterMark: rowOptions.rowStreamHighWaterMark,
    // Node calls read() again only after push(). Pushing one row per call means
    // loadNextBatch() never runs while rows are left, and rows from a loaded batch
    // are pushed without a promise.
    read() {
      const row = reader.nextRow();
      if (row !== null) {
        this.push(row);
        return;
      }
      reader
        .loadNextBatch()
        .then((loaded) => this.push(loaded ? reader.nextRow() : null))
        .catch((err: Error) => this.destroy(err));
    },
    destroy(err, callback) {
      reader.close();
      callback(err);
    },
  });
}
