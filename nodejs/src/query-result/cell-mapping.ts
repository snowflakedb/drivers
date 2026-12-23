import type { CoreColumnInstance } from '../core/index.js';
import type { DataType, RowOptions } from './types.js';
import { variantConverter } from './value-converters.js';

// VARIANT, OBJECT and ARRAY cells come from the Rust bridge as JSON text, and
// this file parses them into JS values. The user can keep them as text with
// fetchAsString, for example fetchAsString: ['Object'] for OBJECT columns.
//
// The bridge makes the same choice on its side, in
// `ColumnDecoder::fetch_as_string_type` (nodejs_bridge/src/rows/column_reader.rs).
// For a column kept as text, it returns NULL as the string 'NULL'. So both sides
// must map each column type to the same fetchAsString value. Otherwise this file
// tries to parse 'NULL' and the query fails.
const FETCH_AS_STRING_TYPE_BY_JSON_COLUMN_TYPE = new Map<string, DataType>([
  ['variant', 'JSON'],
  ['object', 'Object'],
  ['array', 'Array'],
]);

interface RowFormatterOptions {
  columns: CoreColumnInstance[];
  rowOptions: RowOptions;
}

export type RowFormatter = (rawRow: unknown[]) => unknown[] | Record<string, unknown>;

export function createRowFormatter({ columns, rowOptions }: RowFormatterOptions): RowFormatter {
  const columnNames = columns.map((column) => column.getName());

  const jsonColumnIndexes: number[] = [];
  for (const column of columns) {
    const fetchAsStringType = FETCH_AS_STRING_TYPE_BY_JSON_COLUMN_TYPE.get(column.getType());
    if (fetchAsStringType && !rowOptions.fetchAsString.includes(fetchAsStringType)) {
      jsonColumnIndexes.push(column.getIndex());
    }
  }

  return (row) => {
    // The bridge builds a fresh row array per call, so converting cells in
    // place is safe: nothing else holds a reference to this array.
    for (const index of jsonColumnIndexes) {
      row[index] = variantConverter(row[index]);
    }
    if (rowOptions.rowMode === 'array') {
      return row;
    }
    const shaped: Record<string, unknown> = {};
    for (let index = 0; index < row.length; index++) {
      shaped[columnNames[index]] = row[index];
    }
    return shaped;
  };
}
