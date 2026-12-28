import type { Readable } from 'node:stream';
import type { CoreConnectionInstance, CoreStatementInstance } from '../core/index.js';
import type {
  Column,
  RowStatement,
  SessionState,
  SnowflakeError,
  StatementStatus,
  StreamOptions,
} from '../public-types/index.js';
import type { RowOptions, StatementCallback } from './types.js';
import { clientError } from '../error.js';
import { collectRows, createRowStream } from './rows.js';
import { shouldRenameDuplicateColumns } from './types.js';

// TODO:
// Not sure if we actually need to have a wrapper around core statement.
// My initial thought is that we might not be able to implement all public
// driver methods from Rust or that using so many FFI calls won't be efficient.
// Refactor if that won't be the case.
export class RowStatementImpl implements RowStatement {
  #connection: CoreConnectionInstance;
  #core: CoreStatementInstance;
  #rowOptions: RowOptions;
  #isCompleteCallbackGettingRows: boolean;
  #sqlText?: string;
  // TODO: consider removing, split on ';' can produce false positives, kept for backward compatibility
  #multiSqlTexts?: string[];
  #complete?: StatementCallback;

  constructor(
    connection: CoreConnectionInstance,
    core: CoreStatementInstance,
    rowOptions: RowOptions,
    isCompleteCallbackGettingRows: boolean,
    sqlText?: string,
    complete?: StatementCallback,
  ) {
    this.#connection = connection;
    this.#core = core;
    this.#rowOptions = rowOptions;
    this.#isCompleteCallbackGettingRows = isCompleteCallbackGettingRows;
    this.#sqlText = sqlText;
    this.#complete = complete;
  }

  getSqlText(): string | undefined {
    const index = this.#core.getMultiStatementIndex();
    if (index === null || this.#sqlText === undefined) {
      return this.#sqlText;
    }
    this.#multiSqlTexts ??= this.#sqlText.split(';');
    return this.#multiSqlTexts[index];
  }

  getStatus(): StatementStatus {
    return this.#core.getStatus();
  }

  getNumRows(): number | undefined {
    return this.#core.getNumRows() ?? undefined;
  }

  getNumUpdatedRows(): number | undefined {
    return this.#core.getNumUpdatedRows() ?? undefined;
  }

  getQueryId(): string | undefined {
    return this.#core.getQueryId() ?? undefined;
  }

  getRequestId(): string | undefined {
    return this.#core.getRequestId() ?? undefined;
  }

  getSessionState(): SessionState | undefined {
    return this.#core.getSessionState() ?? undefined;
  }

  getColumns(): Column[] | undefined {
    return (
      this.#core.getColumns(shouldRenameDuplicateColumns(this.#rowOptions.rowMode)) ?? undefined
    );
  }

  getColumn(columnIdentifier: string | number): Column | undefined {
    return (
      this.#core.getColumn(
        columnIdentifier,
        shouldRenameDuplicateColumns(this.#rowOptions.rowMode),
      ) ?? undefined
    );
  }

  hasNext(): boolean {
    return this.#core.hasNext();
  }

  NextResult(): void {
    void this.#core
      .nextResult()
      .then(async (advanced) => {
        if (!advanced) {
          return;
        }
        const rows = this.#isCompleteCallbackGettingRows
          ? await collectRows(this.#connection, this.#core, this.#rowOptions)
          : undefined;
        this.#complete?.(undefined, this, rows);
      })
      .catch((err: Error) => {
        this.#complete?.(err as SnowflakeError, this, undefined);
      });
  }

  streamRows(options?: StreamOptions): Readable {
    if (this.#isCompleteCallbackGettingRows) {
      throw clientError(
        'streamRows() requires streamResult: true when a complete callback is passed. Without it, the rows are passed to the complete callback.',
      );
    }
    return createRowStream(this.#connection, this.#core, {
      ...this.#rowOptions,
      fetchAsString: options?.fetchAsString ?? this.#rowOptions.fetchAsString,
    });
  }

  cancel(callback?: StatementCallback): void {
    Promise.resolve()
      .then(() => this.#core.cancel())
      .then(() => callback?.(undefined, this, undefined))
      .catch((err: Error) => callback?.(err as SnowflakeError, this, undefined));
  }
}
