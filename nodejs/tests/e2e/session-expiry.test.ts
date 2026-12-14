import { afterAll, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { createLiveConnection } from './utils/fixtures.js';
import { executeAsync, isRunningNewDriverWithBD } from './utils/index.js';
import {
  jsonResponse,
  loginSuccess,
  logoutSuccess,
  queryRequestFail,
  tokenRequestConnectionReset,
  tokenRequestFail,
  WiremockServer,
} from './utils/wiremock/index.js';

const SESSION_TOKEN_EXPIRED = '390112';
const MASTER_TOKEN_EXPIRED = '390114';
const SESSION_GONE = '390111';

describe('Session Expiry', () => {
  let wiremock: WiremockServer;

  beforeAll(async () => {
    wiremock = await WiremockServer.spawn();
  });

  beforeEach(async () => {
    await wiremock.reset();
  });

  afterAll(async () => {
    await wiremock.destroy();
  });

  it('should report a connection as down once the master token has expired', async () => {
    await wiremock.stub(loginSuccess());
    await wiremock.stub(queryRequestFail(SESSION_TOKEN_EXPIRED, 'Session token expired.'));
    await wiremock.stub(tokenRequestFail(MASTER_TOKEN_EXPIRED, 'Authentication token expired.'));

    const connection = await createLiveConnection(wiremock.connectionOptions, false);
    expect(connection.isUp()).toBe(true);

    await expect(executeAsync(connection, 'select 1')).rejects.toMatchObject({
      error: isRunningNewDriverWithBD('BD#115')
        ? {
            name: 'OperationFailedError',
            code: MASTER_TOKEN_EXPIRED,
            sqlState: '08001',
            isFatal: true,
            message:
              'Master token can never be renewed - full re-authentication required (GS code 390114)',
          }
        : {
            name: 'OperationFailedError',
            code: MASTER_TOKEN_EXPIRED,
            message: 'Authentication token expired.',
          },
    });
    expect(connection.isUp()).toBe(false);
  });

  it('should report a connection as down once the server refuses to renew the session', async () => {
    await wiremock.stub(loginSuccess());
    await wiremock.stub(queryRequestFail(SESSION_TOKEN_EXPIRED, 'Session token expired.'));
    await wiremock.stub(tokenRequestFail(SESSION_GONE, 'Session no longer exists.'));

    const connection = await createLiveConnection(wiremock.connectionOptions, false);
    expect(connection.isUp()).toBe(true);

    await expect(executeAsync(connection, 'select 1')).rejects.toMatchObject({
      error: isRunningNewDriverWithBD('BD#115')
        ? {
            name: 'OperationFailedError',
            code: SESSION_GONE,
            sqlState: '08001',
            isFatal: true,
            message:
              'Failed to refresh session: Session refresh failed: Session no longer exists. (code: 390111)',
          }
        : {
            name: 'OperationFailedError',
            code: SESSION_GONE,
            message: 'Session no longer exists.',
          },
    });
    expect(connection.isUp()).toBe(false);
  });

  // Against a stub that always answers SESSION_TOKEN_EXPIRED the old driver renews and re-sends
  // the query forever, so there is no old-driver outcome to assert.
  it.skipIf(!isRunningNewDriverWithBD('BD#80'))(
    'should report NetworkError when session renewal cannot reach Snowflake after retries',
    async () => {
      await wiremock.stub(loginSuccess());
      await wiremock.stub(queryRequestFail(SESSION_TOKEN_EXPIRED, 'Session token expired.'));
      await wiremock.stub(tokenRequestConnectionReset());
      await wiremock.stub(logoutSuccess());

      const connection = await createLiveConnection({
        ...wiremock.connectionOptions,
        retryTimeout: 3,
      });

      await expect(executeAsync(connection, 'select 1')).rejects.toMatchObject({
        error: {
          name: 'NetworkError',
          code: 401001,
          message: 'Network error. Could not reach Snowflake.',
        },
      });
      expect(connection.isUp()).toBe(true);

      const tokenRequests = await wiremock.findRequests('/session/token-request.*');
      expect(tokenRequests.length).toBeGreaterThan(1);

      expect(await wiremock.findRequests('/queries/v1/query-request.*')).toHaveLength(1);
    },
  );

  it('should retry a transient connection reset during session renewal and complete the query', async () => {
    await wiremock.stub([
      loginSuccess(),
      logoutSuccess(),
      {
        request: {
          method: 'POST',
          urlPathPattern: '/queries/v1/query-request.*',
          headers: {
            Authorization: { equalTo: 'Snowflake Token="mock_session_token"' },
          },
        },
        response: jsonResponse(200, {
          success: false,
          code: SESSION_TOKEN_EXPIRED,
          message: 'Session token expired.',
        }),
      },
      {
        request: {
          method: 'POST',
          urlPathPattern: '/queries/v1/query-request.*',
          headers: {
            Authorization: { equalTo: 'Snowflake Token="renewed-session-token"' },
          },
        },
        response: jsonResponse(200, {
          success: true,
          data: {
            queryId: '01234567-89ab-cdef-0123-456789abcdef',
            rowtype: [
              {
                name: 'C1',
                type: 'text',
                nullable: true,
                length: 16777216,
                byteLength: 16777216,
                precision: null,
                scale: null,
              },
            ],
            rowset: [['ok']],
            total: 1,
            returned: 1,
            queryResultFormat: 'json',
            statementTypeId: 4096,
          },
        }),
      },
      {
        ...tokenRequestConnectionReset(),
        scenarioName: 'renew-reset-retry',
        requiredScenarioState: 'Started',
        newScenarioState: 'retried',
      },
      {
        request: {
          method: 'POST',
          urlPath: '/session/token-request',
        },
        response: jsonResponse(200, {
          success: true,
          data: {
            sessionToken: 'renewed-session-token',
            masterToken: 'renewed-master-token',
            sessionId: 12345,
          },
        }),
        scenarioName: 'renew-reset-retry',
        requiredScenarioState: 'retried',
      },
    ]);

    const connection = await createLiveConnection(wiremock.connectionOptions);
    const { rows } = await executeAsync(connection, 'select 1');

    expect(rows).toEqual([{ C1: 'ok' }]);
    expect(await wiremock.findRequests('/session/token-request.*')).toHaveLength(2);
  });
});
