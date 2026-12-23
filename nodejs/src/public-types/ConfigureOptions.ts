import type { X2jOptions } from 'fast-xml-parser';
import type * as CoreBinary from '../core/binary-types.generated.js';

export type LogLevel = 'ERROR' | 'WARN' | 'INFO' | 'DEBUG' | 'TRACE' | 'OFF';

export interface SnowflakeLogger {
  error(message: string): void;
  warn(message: string): void;
  info(message: string): void;
  debug(message: string): void;
  /**
   * The driver doesn't produce trace-level logs, but this method is kept for backward
   * compatibility with older driver versions.
   */
  trace(message: string): void;
}

export type CustomParser = (rawColumnValue: string) => any;
export type XMlParserConfigOption = X2jOptions;

export type CustomCredentialManager = CoreBinary.CustomCredentialManager;

export interface ConfigureOptions {
  /**
   * How much the driver logs. Any letter case works.
   *
   * - `OFF`: nothing.
   * - `ERROR`: errors only.
   * - `WARN`: errors and warnings.
   * - `INFO`: errors, warnings and info messages.
   * - `DEBUG`: everything.
   * - `TRACE`: same as `DEBUG`. The driver doesn't produce trace-level logs, but
   *   `TRACE` is kept for backward compatibility with older driver versions.
   *
   * @default 'INFO'
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-logs
   */
  logLevel?: LogLevel;

  /**
   * Path of the log file. Missing parent directories are created.
   *
   * Each line is a JSON object such as `{"level":"INFO","message":"[3:04:05.678 PM]: <text>"}`.
   * The text is cut to 500 characters.
   *
   * - `STDOUT` (any letter case) writes to stdout only, with no file.
   * - No file is used while `customLogger` is set or `logLevel` is `OFF`.
   *
   * @default 'snowflake.log'
   */
  logFilePath?: string;

  /**
   * Whether log lines also go to stdout when they are written to the log file.
   * Has no effect when `logFilePath` is `STDOUT` or while `customLogger` is set.
   *
   * @default true
   */
  additionalLogToConsole?: boolean;

  /**
   * A custom logger to receive the driver's log messages instead of the built-in
   * file/console logger. When set, it fully overrides the built-in logging. Each
   * method receives an already level-filtered, formatted, and secret-masked message
   * string (see {@link SnowflakeLogger} for the required interface).
   *
   * Any logger that exposes the five methods works drop-in: pino, bunyan, and the
   * built-in `console` all conform. Winston uses different level names (`verbose`,
   * `silly`) and has no `.trace()`; wrap it with a small adapter.
   *
   * @example
   * // pino / bunyan / console — drop-in:
   * snowflake.configure({ customLogger: require('pino')() });
   *
   * // winston — wrap to map levels:
   * const logger = require('winston').createLogger({ ... });
   * snowflake.configure({
   *   customLogger: {
   *     error: (m) => logger.error(m),
   *     warn:  (m) => logger.warn(m),
   *     info:  (m) => logger.info(m),
   *     debug: (m) => logger.debug(m),
   *     trace: (m) => logger.debug(m), // winston has no trace; fold into debug
   *   },
   * });
   */
  customLogger?: SnowflakeLogger;

  /**
   * Parser for the JSON text of VARIANT, OBJECT, ARRAY and MAP values. It gets one
   * argument, the raw text, and its return value becomes the cell value.
   *
   * The default is `JSON.parse()`. `JSON.parse()` fails on `NaN`, `Infinity` and
   * `undefined`, which Snowflake returns while the `STRICT_JSON_OUTPUT` parameter is
   * `FALSE` (its default value). For example, `ARRAY_CONSTRUCT(1, NULL, 2)` returns
   * `[1, undefined, 2]`. To read such values, either:
   * - set `STRICT_JSON_OUTPUT` to `TRUE`, so Snowflake returns valid JSON;
   * - set this option to a parser that accepts these values.
   *
   * When the parser throws, the driver tries `xmlColumnVariantParser`. When that
   * also throws, the query fails with an `Error` that lists both parse errors.
   *
   * The parser is not called for SQL NULL, for an empty value, or for a column
   * that `fetchAsString` returns as a string.
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   * @see https://docs.snowflake.com/en/sql-reference/parameters#strict-json-output
   */
  jsonColumnVariantParser?: CustomParser;

  /**
   * Custom parser for XML data in `VARIANT` and `OBJECT` columns.
   *
   * The driver always tries `jsonColumnVariantParser` first, so an XML value always
   * costs one failed JSON parse. When both parsers throw, the query fails.
   *
   * The built-in parser uses `fast-xml-parser` and ignores XML attributes by
   * default. Use `xmlParserConfig` to change how XML is parsed. A custom parser does
   * not use `xmlParserConfig`.
   *
   * @see https://docs.snowflake.com/en/developer-guide/node-js/nodejs-driver-consume
   */
  xmlColumnVariantParser?: CustomParser;

  /**
   * Options for `fast-xml-parser`'s `XMLParser`, used by the built-in
   * `xmlColumnVariantParser`. They are passed as is, so every `X2jOptions` option
   * works, for example `ignoreAttributes: false` to keep XML attributes.
   *
   * Has no effect when you set your own `xmlColumnVariantParser`.
   *
   * @default {} (the `fast-xml-parser` defaults)
   */
  xmlParserConfig?: XMlParserConfigOption;

  /**
   * Whether connections use a proxy from the environment when they have no proxy of
   * their own.
   *
   * When `true`, the driver reads the `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and
   * `NO_PROXY` environment variables, in upper or lower case, and the macOS or
   * Windows system proxy settings. When `false`, it uses none of them.
   *
   * @default true
   */
  useEnvProxy?: boolean;

  /**
   * HTTP request timeout for CRL downloads, in milliseconds. Used only when
   * `certRevocationCheckMode` is `ENABLED` or `ADVISORY`.
   *
   * When the download fails:
   * - with `ENABLED`, the connection fails;
   * - with `ADVISORY`, a warning is logged and the connection continues.
   *
   * @default 10000
   */
  crlDownloadTimeout?: number;

  /**
   * Maximum allowed size of a CRL download, in bytes. Used only when
   * `certRevocationCheckMode` is `ENABLED` or `ADVISORY`.
   *
   * When a CRL is larger:
   * - with `ENABLED`, the connection fails;
   * - with `ADVISORY`, a warning is logged and the connection continues.
   *
   * @default 20971520 (20 MB)
   */
  crlDownloadMaxSize?: number;

  /**
   * Time after which cached CRL entries are invalidated, in milliseconds.
   *
   * Used only when `certRevocationCheckMode` is `ENABLED` or `ADVISORY`, and
   * `crlInMemoryCache` or `crlOnDiskCache` is `true`.
   *
   * @default 86400000 (24 hours)
   */
  crlCacheValidityTime?: number;

  /**
   * Directory for the on-disk CRL cache.
   *
   * Used only when `certRevocationCheckMode` is `ENABLED` or `ADVISORY`, and
   * `crlOnDiskCache` is `true`.
   *
   * @default `SNOWFLAKE_CRL_ON_DISK_CACHE_DIR` when set, otherwise:
   * - macOS: `~/Library/Caches/snowflake/crls`
   * - Linux: `$XDG_CACHE_HOME/snowflake/crls`, or `~/.cache/snowflake/crls`
   * - Windows: `%LOCALAPPDATA%\snowflake\crls`
   */
  crlCacheDir?: string;

  /**
   * Token store that replaces the driver's built-in storage for cached login tokens.
   *
   * Used only when `clientStoreTemporaryCredential` is `true` (the default) to store
   * ID tokens, MFA tokens, OAuth access and refresh tokens, and DPoP private keys.
   *
   * Failures are logged but ignored, and authentication continues. A failed `read`
   * means another login prompt.
   */
  customCredentialManager?: CustomCredentialManager;
}
