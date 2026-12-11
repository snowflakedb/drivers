// Users get the native `Column` objects from `nodejs_bridge`, typed as this interface.
// napi could generate the same type and docs from the Rust code.
// The type lives here like the rest of `public-types/`, so one folder shows
// everything type exported to users.
export interface Column {
  /**
   * Returns the name of this column.
   *
   * With `rowMode` set to `object_with_renamed_duplicated_columns`, a repeated name
   * has the same `_2`, `_3`, ... suffix as the row keys.
   */
  getName(): string;

  /**
   * Returns the index of this column. The first column has index 0.
   */
  getIndex(): number;

  /**
   * Returns the id of this column. It is the same value as {@link Column.getIndex}.
   */
  getId(): number;

  /**
   * Returns the type of this column in lower case, as reported by the server.
   *
   * Values returned today:
   * `fixed`, `real`, `decfloat`, `text`, `binary`, `boolean`, `date`, `time`,
   * `timestamp_ltz`, `timestamp_ntz`, `timestamp_tz`, `variant`, `object`,
   * `array`, `vector`, `interval_year_month`, `interval_day_time`.
   *
   * Some types do not have their own value:
   * - MAP and FILE are reported as `object`.
   * - GEOGRAPHY and GEOMETRY are reported as `object`, `text` or `binary`, depending on
   *   `GEOGRAPHY_OUTPUT_FORMAT` / `GEOMETRY_OUTPUT_FORMAT`.
   *
   * The server may report other types in the future.
   */
  getType(): string;

  /**
   * Returns the scale of this column, or `null` when the column type has no scale.
   *
   * - `NUMBER`: the number of digits after the decimal point, for example `2` for
   *   `NUMBER(30, 2)` and `0` for `INT`.
   * - `TIME` and `TIMESTAMP_*`: the number of digits for fractions of a second, for
   *   example `3` for `TIME(3)` and `9` for `TIME`.
   */
  getScale(): number | null;

  /**
   * Returns the precision of this column, or `null` when the column type has no
   * precision.
   *
   * - `NUMBER`: the total number of digits, for example `30` for `NUMBER(30, 2)` and
   *   `38` for `INT`.
   * - `DECFLOAT`: `38`, the number of significant digits.
   * - `TIME` and `TIMESTAMP_*`: `0`. Their digits for fractions of a second are the
   *   scale, see {@link Column.getScale}.
   */
  getPrecision(): number | null;

  /**
   * Returns true if this column is nullable.
   */
  isNullable(): boolean;

  /**
   * Returns true if this column is type STRING.
   */
  isString(): boolean;

  /**
   * Returns true if this column is type BINARY.
   */
  isBinary(): boolean;

  /**
   * Returns true if this column is type NUMBER or FLOAT.
   */
  isNumber(): boolean;

  /**
   * Returns true if this column is type DECFLOAT.
   */
  isDecfloat(): boolean;

  /**
   * Returns true if this column is type BOOLEAN.
   */
  isBoolean(): boolean;

  /**
   * Returns true if this column is type DATE.
   */
  isDate(): boolean;

  /**
   * Returns true if this column is type TIME.
   */
  isTime(): boolean;

  /**
   * Returns true if this column is type TIMESTAMP.
   */
  isTimestamp(): boolean;

  /**
   * Returns true if this column is type TIMESTAMP_LTZ.
   */
  isTimestampLtz(): boolean;

  /**
   * Returns true if this column is type TIMESTAMP_NTZ.
   */
  isTimestampNtz(): boolean;

  /**
   * Returns true if this column is type TIMESTAMP_TZ.
   */
  isTimestampTz(): boolean;

  /**
   * Returns true if this column is type VARIANT, OBJECT, ARRAY or MAP.
   */
  isVariant(): boolean;

  /**
   * Returns true if this column is type OBJECT.
   */
  isObject(): boolean;

  /**
   * Returns true if this column is type ARRAY.
   */
  isArray(): boolean;

  /**
   * Returns true if this column is reported as type `map`. MAP columns are reported
   * as `object` today (see {@link Column.getType}), so this is false for them.
   */
  isMap(): boolean;

  /**
   * Returns true if this column is type INTERVAL YEAR TO MONTH, INTERVAL YEAR or
   * INTERVAL MONTH.
   */
  isIntervalYearMonth(): boolean;

  /**
   * Returns true if this column is a day-time INTERVAL type, such as
   * INTERVAL DAY TO SECOND, INTERVAL HOUR or INTERVAL MINUTE TO SECOND.
   */
  isIntervalDayTime(): boolean;

  /**
   * Returns true if this column is type VECTOR.
   */
  isVector(): boolean;
}
