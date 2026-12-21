import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it, onTestFinished, vi } from 'vitest';
import type { Connection } from '../../types/sdk-types.js';
import { createConsoleCapture } from '../../utils/fixtures.js';
import { stubEnv } from '../utils/env.js';
import { createTempDir, createTemporaryTable } from '../utils/fixtures.js';
import {
  connectAsyncWithErrorBD,
  destroyConnectionAsync,
  executeAsync,
  isRunningNewDriverWithBD,
  snowflake,
  TEST_CONNECTION_OPTIONS,
} from '../utils/index.js';
import { getSessionParameterFromServer, verifySimpleQuery } from '../utils/query.js';

describe('tests/definitions/shared/session/connection_config_file.feature', () => {
  it('should connect using the default profile when no connection options are given', async () => {
    // Given connections.toml defines a "default" profile with valid credentials
    createConnectionsToml({ default: createValidProfile() });

    // When a connection is opened with no connection options
    const connection = await createBareConnection();

    // Then SELECT 1 returns 1
    await verifySimpleQuery(connection);
  });

  it('should honor SNOWFLAKE_DEFAULT_CONNECTION_NAME', async () => {
    // Given connections.toml defines a valid "fromFile" profile and an invalid "default" profile
    createConnectionsToml({
      default: { account: 'not-a-real-account' },
      fromFile: createValidProfile(),
    });
    // And SNOWFLAKE_DEFAULT_CONNECTION_NAME is "fromFile"
    stubEnv('SNOWFLAKE_DEFAULT_CONNECTION_NAME', 'fromFile');

    // When a connection is opened with no connection options
    const connection = await createBareConnection();

    // Then SELECT 1 returns 1
    await verifySimpleQuery(connection);
  });

  it('should connect a pool when no connection options are given', async () => {
    // Given connections.toml defines a "default" profile with valid credentials
    createConnectionsToml({ default: createValidProfile() });

    // When a pool is opened with no connection options
    const pool = snowflake.createPool(undefined, { max: 1, min: 0 });
    onTestFinished(async () => {
      await pool.drain();
      await pool.clear();
    });

    // Then SELECT 1 returns 1
    await pool.use((connection) => verifySimpleQuery(connection));
  });

  describe.skipIf(!isRunningNewDriverWithBD('BD#103'))('BD#103', () => {
    it('should connect using a named profile from connections.toml', async () => {
      // Given connections.toml defines a "fromFile" profile with valid credentials
      createConnectionsToml({ fromFile: createValidProfile() });

      // When a connection is opened with connection name "fromFile"
      const connection = snowflake.createConnection({ connectionName: 'fromFile' });
      await connection.connectAsync();
      onTestFinished(async () => {
        await destroyConnectionAsync(connection);
      });

      // Then SELECT 1 returns 1
      await verifySimpleQuery(connection);
    });

    it('should fall back to a profile defined only in config.toml', async () => {
      // Given config.toml names "fromFile" as the default and defines that profile
      const home = createConfigToml('fromFile', createValidProfile());
      // And connections.toml does not exist
      expect(fs.existsSync(path.join(home, 'connections.toml'))).toBe(false);

      // When a connection is opened with no connection options
      const connection = await createBareConnection();

      // Then SELECT 1 returns 1
      await verifySimpleQuery(connection);
    });

    it('should let explicit options override the profile', async () => {
      // Given connections.toml defines a "fromFile" profile with an invalid account
      createConnectionsToml({ fromFile: { account: 'not-a-real-account' } });

      // When a connection is opened with connection name "fromFile" and valid credentials
      const connection = snowflake.createConnection({
        ...TEST_CONNECTION_OPTIONS,
        connectionName: 'fromFile',
      });
      await connection.connectAsync();
      onTestFinished(async () => {
        await destroyConnectionAsync(connection);
      });

      // Then SELECT 1 returns 1
      await verifySimpleQuery(connection);
    });
  });

  it('should fail when the named profile is missing', async () => {
    // Given connections.toml defines a "default" profile
    createConnectionsToml({ default: { account: 'not-a-real-account' } });

    // When a connection is opened with connection name "missing"
    let createConnection = () => snowflake.createConnection({ connectionName: 'missing' });
    if (!isRunningNewDriverWithBD('BD#103')) {
      stubEnv('SNOWFLAKE_DEFAULT_CONNECTION_NAME', 'missing');
      createConnection = () => snowflake.createConnection();
    }

    // Then the connection fails because the profile does not exist
    await expectProfileLoadFailure(createConnection, {
      name: 'InvalidParameterError',
      code: undefined,
      isFatal: true,
      message: "Configuration error: Connection 'missing' not found in config files",
    });
  });

  it.skipIf(process.platform === 'win32')(
    'should reject a group-or-world-writable connections.toml',
    async () => {
      // Given connections.toml is writable by others
      const file = createConnectionsToml({ default: createValidProfile() });
      fs.chmodSync(file, 0o666);

      // When a connection is opened with no connection options
      const createConnection = () => snowflake.createConnection();

      // Then the connection fails because the file permissions are unsafe
      await expectProfileLoadFailure(createConnection, {
        name: 'Error',
        code: undefined,
        isFatal: true,
        message: `Configuration error: Insecure file permissions on ${file}: File is writable by group or others`,
      });
    },
  );
});

describe('Connection profile keys', () => {
  it('should apply Node.js option names from a profile', async () => {
    createConnectionsToml({
      default: {
        ...snowflake.normalizeConnectionOptions(createValidProfile()),
        queryTag: 'node-option-name-in-profile',
      },
    });
    const connection = await createBareConnection();
    expect(await getSessionParameterFromServer(connection, 'QUERY_TAG')).toBe(
      'node-option-name-in-profile',
    );
  });

  it('should fail naming the profile key when a value has the wrong type', async () => {
    createConnectionsToml({
      default: {
        ...createValidProfile(),
        clientSessionKeepAliveHeartbeatFrequency: 'not-a-number',
      },
    });
    if (isRunningNewDriverWithBD('BD#101') && isRunningNewDriverWithBD('BD#191')) {
      await expect(connectAsyncWithErrorBD(snowflake.createConnection())).rejects.toMatchObject({
        name: 'InvalidParameterError',
        code: undefined,
        isFatal: true,
        message:
          "Configuration error: Configuration validation failed (1 issue(s)): clientSessionKeepAliveHeartbeatFrequency: Expected type Int for parameter 'clientSessionKeepAliveHeartbeatFrequency', got String",
      });
    } else {
      expect(() => snowflake.createConnection()).toThrow(
        expect.objectContaining({
          name: 'InvalidParameterError',
          code: 404024,
          message:
            'Invalid clientSessionKeepAliveHeartbeatFrequency. The specified value must be a number.',
        }),
      );
    }
  });

  it('should use one value when a profile sets an option under two spellings', async () => {
    createConnectionsToml({
      default: {
        ...createValidProfile(),
        clientSessionKeepAlive: true,
        clientSessionKeepAliveHeartbeatFrequency: 1800,
        client_session_keep_alive_heartbeat_frequency: 900,
      },
    });
    const connection = await createBareConnection();
    const value = await getSessionParameterFromServer(
      connection,
      'CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY',
    );
    if (isRunningNewDriverWithBD('BD#194')) {
      expect(value).toBe('900');
    } else {
      expect(value).toBe('1800');
    }
  });

  it('should connect when connections.toml contains unknown or non-Node.js option names', async () => {
    const stdout = createConsoleCapture();
    createConnectionsToml({
      default: {
        ...createValidProfile(),
        not_a_real_option: 'value',
        private_key_file_pwd: 'ignored',
        JWT_TIMEOUT: 30,
      },
    });
    const connection = await createBareConnection();
    await verifySimpleQuery(connection);
    if (isRunningNewDriverWithBD('BD#102')) {
      await vi.waitFor(
        () => {
          const output = stdout.join('');
          expect(output).toContain("Unknown parameter 'not_a_real_option'");
          expect(output).toContain("Unknown parameter 'private_key_file_pwd'");
          expect(output).toContain("Unknown parameter 'JWT_TIMEOUT'");
        },
        { timeout: 2000 },
      );
    }
  });

  describe.skipIf(!isRunningNewDriverWithBD('BD#103'))('BD#103', () => {
    it('should load Node.js option names from config.toml and let connections.toml override under a different spelling', async () => {
      const configProfile = snowflake.normalizeConnectionOptions(createValidProfile());
      delete configProfile.username;
      const home = createConfigToml('default', {
        ...configProfile,
        user: 'wrong-user',
      });
      createConnectionsToml(
        { default: { username: String(TEST_CONNECTION_OPTIONS.username) } },
        home,
      );
      const connection = await createBareConnection();
      await verifySimpleQuery(connection);
    });

    it('should warn about an unknown option in config.toml', async () => {
      const stdout = createConsoleCapture();
      createConfigToml('default', {
        ...createValidProfile(),
        not_a_real_option: 'value',
      });
      const connection = await createBareConnection();
      await verifySimpleQuery(connection);
      await vi.waitFor(
        () => {
          expect(stdout.join('')).toContain("Unknown parameter 'not_a_real_option'");
        },
        { timeout: 2000 },
      );
    });

    it('should fail naming the profile key when config.toml has a value of the wrong type', async () => {
      createConfigToml('default', {
        ...createValidProfile(),
        jwtTimeout: 'not-a-number',
      });
      await expectProfileLoadFailure(() => snowflake.createConnection(), {
        name: 'InvalidParameterError',
        code: undefined,
        isFatal: true,
        message:
          "Configuration error: Configuration validation failed (1 issue(s)): jwtTimeout: Expected type Int for parameter 'jwtTimeout', got String",
      });
    });
  });
});

describe('Options the JavaScript layer handles in a profile', () => {
  it('should apply row decoding options from a profile', async () => {
    const stdout = createConsoleCapture();
    createConnectionsToml({
      default: {
        ...createValidProfile(),
        fetchAsString: ['Boolean'],
        representNullAsStringNull: false,
        rowMode: 'array',
        jsTreatIntegerAsBigInt: true,
      },
    });
    const connection = await createBareConnection();
    const { rows } = await executeAsync(connection, 'SELECT TRUE AS B, NULL::BOOLEAN AS N');
    const { rows: parameterRows } = await executeAsync(
      connection,
      "SHOW PARAMETERS LIKE 'JS_TREAT_INTEGER_AS_BIGINT'",
      { rowMode: 'object' },
    );
    if (isRunningNewDriverWithBD('BD#196')) {
      expect(rows).toEqual([{ B: true, N: null }]);
      expect(parameterRows).toMatchObject([{ value: 'false' }]);
      await expectUnknownParameterWarnings(stdout, [
        'fetchAsString',
        'representNullAsStringNull',
        'rowMode',
        'jsTreatIntegerAsBigInt',
      ]);
    } else {
      expect(rows).toEqual([['TRUE', null]]);
      expect(parameterRows).toMatchObject([{ value: 'true' }]);
    }
  });

  it('should apply statement options from a profile', async () => {
    const stdout = createConsoleCapture();
    createConnectionsToml({
      default: {
        ...createValidProfile(),
        streamResult: true,
        rowStreamHighWaterMark: 25,
        arrayBindingThreshold: 2,
      },
    });
    const connection = await createBareConnection();
    const tableName = await createTemporaryTable(connection, 'ID NUMBER');
    await executeAsync(connection, `INSERT INTO ${tableName} (ID) VALUES (?)`, {
      binds: [[1], [2], [3]],
    });

    const selectIds = `SELECT ID FROM ${tableName} ORDER BY ID`;
    const { rows } = await executeAsync(connection, selectIds);
    const { statement } = await executeAsync(connection, selectIds, { streamResult: true });
    const stream = statement.streamRows();
    const highWaterMark = stream.readableHighWaterMark;
    expect(await stream.toArray()).toEqual([{ ID: 1 }, { ID: 2 }, { ID: 3 }]);

    if (isRunningNewDriverWithBD('BD#196')) {
      expect(rows).toEqual([{ ID: 1 }, { ID: 2 }, { ID: 3 }]);
      expect(highWaterMark).toBe(10);
      await expectUnknownParameterWarnings(stdout, [
        'streamResult',
        'rowStreamHighWaterMark',
        'arrayBindingThreshold',
      ]);
    } else {
      expect(rows).toBeUndefined();
      expect(highWaterMark).toBe(25);
      const { rows: bindStageFiles } = await executeAsync(connection, 'LIST @SYSTEM$BIND', {
        streamResult: false,
      });
      expect(bindStageFiles.length).toBeGreaterThanOrEqual(1);
    }
  });
});

async function expectUnknownParameterWarnings(stdout: string[], keys: string[]): Promise<void> {
  await vi.waitFor(
    () => {
      const output = stdout.join('');
      for (const key of keys) {
        expect(output).toContain(`Unknown parameter '${key}'`);
      }
    },
    { timeout: 2000 },
  );
}

async function expectProfileLoadFailure(
  createConnection: () => Connection,
  newDriverError: Record<string, unknown>,
): Promise<void> {
  if (isRunningNewDriverWithBD('BD#101') && isRunningNewDriverWithBD('BD#103')) {
    await expect(connectAsyncWithErrorBD(createConnection())).rejects.toMatchObject(newDriverError);
  } else {
    expect(createConnection).toThrow(
      expect.objectContaining({
        name: 'MissingParameterError',
        code: 404001,
        message: 'Connection options must be specified.',
      }),
    );
  }
}

function createSnowflakeHome(): string {
  const home = createTempDir({ prefix: 'connection-config-file-' }).path;
  stubEnv({
    SNOWFLAKE_HOME: home,
    SNOWFLAKE_DEFAULT_CONNECTION_NAME: undefined,
  });
  return home;
}

async function createBareConnection(): Promise<Connection> {
  const connection = snowflake.createConnection();
  await connection.connectAsync();
  onTestFinished(async () => {
    await destroyConnectionAsync(connection);
  });
  return connection;
}

function createValidProfile(): Record<string, unknown> {
  const options = TEST_CONNECTION_OPTIONS;
  const profile: Record<string, unknown> = {
    account: String(options.account),
    user: String(options.username),
    warehouse: String(options.warehouse),
    database: String(options.database),
    schema: String(options.schema),
    role: String(options.role),
  };
  if (options.host !== undefined) {
    profile.host = String(options.host);
  }
  if (options.password !== undefined) {
    profile.password = String(options.password);
  }
  if (options.authenticator !== undefined) {
    profile.authenticator = String(options.authenticator);
  }
  if (options.privateKey !== undefined) {
    const keyPath = createTempDir({ prefix: 'connection-config-key-' }).writeFile(
      'key.p8',
      String(options.privateKey),
    );
    fs.chmodSync(keyPath, 0o600);
    profile.private_key_file = keyPath;
  }
  if (options.privateKeyPass !== undefined) {
    profile.private_key_pass = String(options.privateKeyPass);
  }
  return profile;
}

function createConnectionsToml(
  profiles: Record<string, Record<string, unknown>>,
  home = createSnowflakeHome(),
): string {
  const file = path.join(home, 'connections.toml');
  const body = Object.entries(profiles)
    .map(([name, fields]) => `[${name}]\n${toTomlKeyValues(fields)}`)
    .join('\n');
  fs.writeFileSync(file, body, { mode: 0o600 });
  return file;
}

function createConfigToml(name: string, fields: Record<string, unknown>): string {
  const home = createSnowflakeHome();
  const body = `default_connection_name = ${JSON.stringify(name)}\n\n[connections.${name}]\n${toTomlKeyValues(fields)}`;
  fs.writeFileSync(path.join(home, 'config.toml'), body, { mode: 0o600 });
  return home;
}

function toTomlKeyValues(fields: Record<string, unknown>): string {
  return Object.entries(fields)
    .map(([key, value]) => `${key} = ${JSON.stringify(value)}`)
    .join('\n');
}
