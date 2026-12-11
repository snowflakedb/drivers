// The public API of the `snowflake-sdk` package: every value and type users can import.
// `index.ts` explains how it is exported.
export { SnowflakeDate } from './query-result/SnowflakeDate.js';
export { createConnection, serializeConnection, deserializeConnection } from './connection.js';
export { default as ErrorCode } from './constants/ErrorCode.js';
export { createPool } from './create-pool.js';
export { normalizeConnectionOptions } from './normalize-connection-options.js';
export { getFipsStatus } from './core/index.js';
export { updateGlobalConfig as configure } from './global-config.js';

// TODO(SNOW-4710802): Every public type must be stored in public-types/*
export type { ConnectionCallback } from './connection.js';
export type {
  Column,
  ConfigureOptions,
  Connection,
  ConnectionOptions,
  CustomCredentialManager,
  CustomParser,
  FetchResultOptions,
  LogLevel,
  QueryStatus,
  RowStatement,
  SessionState,
  SnowflakeError,
  SnowflakeLogger,
  StatementOption,
  StatementStatus,
  StreamOptions,
  XMlParserConfigOption,
} from './public-types/index.js';
export type { Bind, Binds, InsertBinds } from './query-result/binds.js';
export type { StatementCallback, DataType, RowMode } from './query-result/types.js';
export type { Pool, PoolOptions } from './create-pool.js';
export type { FipsStatus } from './core/binary-types.generated.js';
