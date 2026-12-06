import { createRequire } from 'node:module';
import { afterAll, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import type { ConnectionOptions } from '../types/sdk-types.js';
import { createLiveConnection } from './utils/fixtures.js';
import {
  IS_RUNNING_FOR_OLD_DRIVER,
  isRunningNewDriverWithBD,
  NOT_IMPLEMENTED_IN_NEW_DRIVER,
} from './utils/index.js';
import { loginSuccess, logoutSuccess, WiremockServer } from './utils/wiremock/index.js';

describe('Login Request Body', () => {
  let wiremock: WiremockServer;

  async function connectAndGetLoginRequestData(
    overrides: Partial<ConnectionOptions> = {},
  ): Promise<Record<string, any>> {
    await createLiveConnection({ ...wiremock.connectionOptions, ...overrides });
    const [loginRequest] = await wiremock.findRequests('/session/v1/login-request.*');
    return JSON.parse(loginRequest.body).data;
  }

  beforeAll(async () => {
    wiremock = await WiremockServer.spawn();
  });

  beforeEach(async () => {
    await wiremock.reset();
    await wiremock.stub([loginSuccess(), logoutSuccess()]);
  });

  afterAll(async () => {
    await wiremock.destroy();
  });

  it('should contain CLIENT_APP_ID and CLIENT_APP_VERSION', async () => {
    const data = await connectAndGetLoginRequestData();
    expect(data.CLIENT_APP_ID).toBe('JavaScript');
    expect(data.CLIENT_APP_VERSION).toBe(
      IS_RUNNING_FOR_OLD_DRIVER
        ? (createRequire(import.meta.url)('snowflake-sdk-old/package.json').version as string)
        : (createRequire(import.meta.url)('snowflake-sdk/package.json').version as string),
    );
  });

  it('should send a password-only PAT as TOKEN', async () => {
    const data = await connectAndGetLoginRequestData({
      account: 'MOCK_ACCOUNT_NAME',
      authenticator: 'PROGRAMMATIC_ACCESS_TOKEN',
      password: 'MOCK_TOKEN',
    });
    expect(data.TOKEN).toBe('MOCK_TOKEN');
    expect(data.AUTHENTICATOR).toBe('PROGRAMMATIC_ACCESS_TOKEN');
  });

  describe('resultPrefetch', () => {
    it('should send resultPrefetch as the CLIENT_PREFETCH_THREADS session parameter', async () => {
      const { SESSION_PARAMETERS } = await connectAndGetLoginRequestData({ resultPrefetch: 7 });
      if (isRunningNewDriverWithBD('BD#180')) {
        expect(SESSION_PARAMETERS.CLIENT_PREFETCH_THREADS).toBe('7');
      } else {
        expect(SESSION_PARAMETERS).not.toHaveProperty('CLIENT_PREFETCH_THREADS');
      }
    });

    it('should not send CLIENT_PREFETCH_THREADS when resultPrefetch is not set', async () => {
      const { SESSION_PARAMETERS } = await connectAndGetLoginRequestData();
      expect(SESSION_PARAMETERS?.CLIENT_PREFETCH_THREADS).toBeUndefined();
    });
  });

  describe.skipIf(!isRunningNewDriverWithBD('BD#193'))('sessionParameters', () => {
    it('should send sessionParameters as uppercase SESSION_PARAMETERS with string values', async () => {
      const { SESSION_PARAMETERS } = await connectAndGetLoginRequestData({
        sessionParameters: { timezone: 'UTC', JS_TREAT_INTEGER_AS_BIGINT: true, Week_Start: 1 },
      });
      expect(SESSION_PARAMETERS).toMatchObject({
        TIMEZONE: 'UTC',
        JS_TREAT_INTEGER_AS_BIGINT: 'true',
        WEEK_START: '1',
      });
      expect(SESSION_PARAMETERS).not.toHaveProperty('timezone');
    });

    it('should prefer sessionParameters over the matching connection options', async () => {
      const { SESSION_PARAMETERS } = await connectAndGetLoginRequestData({
        jsTreatIntegerAsBigInt: true,
        arrayBindingThreshold: 10,
        resultPrefetch: 7,
        queryTag: 'from-option',
        sessionParameters: {
          js_treat_integer_as_bigint: false,
          CLIENT_STAGE_ARRAY_BINDING_THRESHOLD: 20,
          client_prefetch_threads: 3,
          QUERY_TAG: 'from-session-parameters',
        },
      });
      expect(SESSION_PARAMETERS).toMatchObject({
        JS_TREAT_INTEGER_AS_BIGINT: 'false',
        CLIENT_STAGE_ARRAY_BINDING_THRESHOLD: '20',
        CLIENT_PREFETCH_THREADS: '3',
        QUERY_TAG: 'from-session-parameters',
      });
    });
  });

  describe('CLIENT_ENVIRONMENT', () => {
    it('should contain APPLICATION if passed in connection config', async () => {
      const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData({
        application: 'test-application',
      });
      expect(CLIENT_ENVIRONMENT.APPLICATION).toBe('test-application');
    });

    it('should contain the entry script as APPLICATION_PATH', async () => {
      const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData();
      expect(CLIENT_ENVIRONMENT.APPLICATION_PATH).toEqual(expect.stringMatching(/\S/));
      expect(CLIENT_ENVIRONMENT.APPLICATION_PATH).toBe(
        createRequire(import.meta.url).main?.filename || process.argv[1],
      );
    });

    it('should contain instruction set architecture (ISA)', async () => {
      const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData();
      if (isRunningNewDriverWithBD('BD#81')) {
        const rustArchByNodeArch: Partial<Record<NodeJS.Architecture, string>> = {
          arm64: 'aarch64',
          x64: 'x86_64',
        };
        expect(CLIENT_ENVIRONMENT.ISA).toBe(rustArchByNodeArch[process.arch]);
      } else {
        expect(CLIENT_ENVIRONMENT.ISA).toBe(process.arch);
      }
    });

    // In order for this to work in the new driver, log_manager should be registered by the bridge.
    it.skipIf(process.platform !== 'linux' || NOT_IMPLEMENTED_IN_NEW_DRIVER)(
      'should contain OS_DETAILS on Linux',
      async () => {
        const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData();
        expect(Object.keys(CLIENT_ENVIRONMENT.OS_DETAILS).length).toBeGreaterThanOrEqual(1);
      },
    );

    it.skipIf(NOT_IMPLEMENTED_IN_NEW_DRIVER || process.platform === 'linux')(
      'should send null OS_DETAILS on non-Linux platforms',
      async () => {
        const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData();
        expect(CLIENT_ENVIRONMENT.OS_DETAILS).toBeNull();
      },
    );

    it.skipIf(NOT_IMPLEMENTED_IN_NEW_DRIVER)(
      'should contain LIBC_FAMILY and LIBC_VERSION on Linux or null on other platforms',
      async () => {
        const { CLIENT_ENVIRONMENT } = await connectAndGetLoginRequestData();
        if (process.platform === 'linux') {
          expect(CLIENT_ENVIRONMENT.LIBC_FAMILY).toMatch(/^(glibc|musl)$/);
          expect(CLIENT_ENVIRONMENT.LIBC_VERSION).toEqual(expect.any(String));
          expect(CLIENT_ENVIRONMENT.LIBC_VERSION).not.toBe('');
        } else {
          expect(CLIENT_ENVIRONMENT.LIBC_FAMILY).toBeNull();
          expect(CLIENT_ENVIRONMENT.LIBC_VERSION).toBeNull();
        }
      },
    );
  });
});
