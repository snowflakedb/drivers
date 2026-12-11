import type { CoreQueryBindings } from '../core/index.js';
import { CoreQueryBindingFormat } from '../core/index.js';

export type Bind = string | number | boolean | Date | null;
export type InsertBinds = readonly Bind[][];
export type Binds = readonly Bind[] | InsertBinds;

type SnowflakeBindType = 'BOOLEAN' | 'VARIANT' | 'FIXED' | 'REAL' | 'TEXT';
type BindText = string | null;

interface ServerBind {
  type: SnowflakeBindType;
  value: BindText | BindText[];
}

function isMultiRowBinding(binds: Binds): binds is InsertBinds {
  return binds.length > 0 && Array.isArray(binds[0]);
}

// This maps every value to a coarse set of logical bind types (BOOLEAN, VARIANT,
// FIXED, REAL, TEXT) and leaves the server to recast the stringified value into the
// column's final type. It matches the old driver, but the Python and JDBC drivers bind
// dedicated types (DATE, TIME, TIMESTAMP_*, BINARY) with epoch-based encodings, which
// avoids that server-side recast. A JS Date binds as TEXT with its UTC ISO string, which
// the server parses with the session's DATE/TIME/TIMESTAMP input format.
// Aligning with the other drivers is tracked as a TODO in BCR_LOG.md.
function snowflakeTypeOf(value: unknown): SnowflakeBindType {
  if (typeof value === 'boolean') return 'BOOLEAN';
  if (value instanceof Date) return 'TEXT';
  if (value !== null && typeof value === 'object') return 'VARIANT';
  if (typeof value === 'number') return Number.isInteger(value) ? 'FIXED' : 'REAL';
  return 'TEXT';
}

function stringifyBindValue(value: unknown): string {
  if (typeof value === 'string') return value;
  if (value instanceof Date) return value.toJSON();
  return JSON.stringify(value);
}

function bindValueToText(value: unknown): BindText {
  // null stays null so `SET name = :1` binds a SQL NULL, not the literal 'null'.
  if (value === null) return null;
  return stringifyBindValue(value);
}

export function buildBindsMap(binds: Binds): Record<string, ServerBind> {
  const rows: readonly (readonly Bind[])[] = isMultiRowBinding(binds) ? binds : [binds];
  const columnCount = rows[0]?.length ?? 0;
  const multiRow = isMultiRowBinding(binds);

  const bindMap: Record<string, ServerBind> = {};
  for (let column = 0; column < columnCount; column++) {
    const valuesForColumn = rows.map((row) => row[column]);
    bindMap[String(column + 1)] = {
      type: snowflakeTypeOf(valuesForColumn[0]),
      value: multiRow ? valuesForColumn.map(bindValueToText) : bindValueToText(valuesForColumn[0]),
    };
  }
  return bindMap;
}

// A bound value is one value that fills one `?` placeholder in one row. The stage threshold
// counts these values across all rows, not the rows themselves.
function countBoundValues(binds: InsertBinds): number {
  return binds.reduce((total, row) => total + row.length, 0);
}

const CSV_CHARS_REQUIRING_QUOTES = /["\\,\n\t]/;

function toCsvField(value: unknown): string {
  // A bare empty field is a NULL; a quoted "" is an empty string. The emptiness
  // check runs on the raw value's string form, so an empty array -- whose string
  // form is "" -- also serializes to "", not "[]".
  if (value === null) return '';
  if (String(value) === '') return '""';
  const text = stringifyBindValue(value);
  return CSV_CHARS_REQUIRING_QUOTES.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}

export function buildBindsCsv(binds: InsertBinds): string {
  const lines = binds.map((row) => row.map(toCsvField).join(','));
  return lines.join('\n') + '\n';
}

interface PreparedBindings {
  bindings?: CoreQueryBindings;
  buildFallbackInlineBindings?: () => string;
}

// Binds are serialized here in JS, not in the bridge. This needs two workarounds:
// - `getThreshold` is a function, because reading the threshold blocks the JS thread
//   (`block_on` in the bridge), and only multi-row binds need it.
// - The retry with inline binds after a failed stage upload runs in the bridge, so the bridge
//   calls `buildFallbackInlineBindings` for the JSON payload.
// In the future we might pass the raw binds to `#core.execute` and let the bridge or sf_core
// build the CSV or JSON payload, so both workarounds go away.
export function prepareBindings(getThreshold: () => number, binds?: Binds): PreparedBindings {
  if (!binds?.length) return {};

  if (isMultiRowBinding(binds) && countBoundValues(binds) > getThreshold()) {
    return {
      bindings: { format: CoreQueryBindingFormat.Csv, data: buildBindsCsv(binds) },
      buildFallbackInlineBindings: () => JSON.stringify(buildBindsMap(binds)),
    };
  }
  return {
    bindings: { format: CoreQueryBindingFormat.Json, data: JSON.stringify(buildBindsMap(binds)) },
  };
}
