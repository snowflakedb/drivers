import type { RowStatement, SnowflakeError } from '../public-types/index.js';

// TODO: consider converting to an enum -- these string literals are reused
// as bare values across many test cases, which risks silent typos. Public API
// callers pass RowMode as a plain string today, so figure out how to make the
// enum still accept those string literals as input before converting.
export type RowMode = 'array' | 'object' | 'object_with_renamed_duplicated_columns';

// TODO: move this check into the bridge, so it decides from the row mode itself.
export function shouldRenameDuplicateColumns(rowMode: RowMode): boolean {
  return rowMode === 'object_with_renamed_duplicated_columns';
}

export type DataType =
  | 'String'
  | 'Boolean'
  | 'Number'
  | 'Date'
  | 'JSON'
  | 'Buffer'
  | 'Object'
  | 'Array';

export type CellConverter = (value: unknown) => unknown;

export interface RowOptions {
  representNullAsStringNull: boolean;
  rowMode: RowMode;
  fetchAsString: DataType[];
  rowStreamHighWaterMark: number;
}

export type StatementCallback = (
  err: SnowflakeError | undefined,
  stmt: RowStatement,
  rows?: any[],
) => void;
