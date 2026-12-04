// Honest counterparts (success, IdP-reject timeout, obtain+reuse ID token) live in
// nodejs/tests/e2e/authentication/external-browser.test.ts. Open leftovers are listed
// under this file in MIGRATION_PLAN.md. Cached-token rejection and re-caching live in
// sf_core/tests/integration/authentication/external_browser_id_token_cache.rs.
const assert = require('assert');
const connParameters = require('./connectionParameters');
const AuthTest = require('./authTestsBaseClass.js');
const authUtil = require('../../lib/authentication/authentication_util');
// since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
const { buildCacheKey, CacheTokenType } = require('../../lib/authentication/cache_key_builder');

describe('External browser authentication tests', function () {
  const provideBrowserCredentialsPath = '/externalbrowser/provideBrowserCredentials.js';
  const login = connParameters.snowflakeTestBrowserUser;
  const password = connParameters.snowflakeAuthTestOktaPass;
  let authTest;

  beforeEach(async () => {
    authTest = new AuthTest();
    await authTest.cleanBrowserProcesses();
  });

  afterEach(async () => {
    await authTest.destroyConnection();
  });

  describe('External browser tests', async () => {
    // since-snapshot: changed in d603662c (earlier version was migrated and removed from this folder)
    it('Mismatched Username', async () => {
      const connectionOption = {
        ...connParameters.externalBrowser,
        username: 'differentUsername',
        clientStoreTemporaryCredential: false,
      };
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'success', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyErrorWasThrown(
        /The user you were trying to authenticate as differs from the user currently logged in at the IDP/,
      );
      await authTest.verifyConnectionIsNotUp(
        'Unable to perform operation using terminated connection.',
      );
    });
  });

  // since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
  describe('ID Token authentication tests', async () => {
    const connectionOption = {
      ...connParameters.externalBrowser,
      clientStoreTemporaryCredential: true,
    };
    const idTokenKey = buildCacheKey({
      tokenType: CacheTokenType.ID_TOKEN,
      snowflakeHost: connectionOption.host,
      username: connectionOption.username,
    });

    let firstIdToken;

    before(async () => {
      await authUtil.removeFromCache(idTokenKey);
    });

    after(async () => {
      await authUtil.removeFromCache(idTokenKey);
    });

    it('obtains the id token from the server and saves it on the local storage', async function () {
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'success', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('the token is saved in the credential manager', async function () {
      firstIdToken = await authUtil.removeFromCache(idTokenKey);
      assert.notStrictEqual(firstIdToken, null);
    });

    it('authenticates by token, browser credentials not needed', async function () {
      authTest.createConnection(connectionOption);
      await authTest.connectAsync();
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('opens browser again when token is incorrect', async function () {
      await authUtil.removeFromCache(idTokenKey);
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'success', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('refreshes the token for credential cache key', async function () {
      const newToken = await authUtil.readCache(idTokenKey);
      assert.notStrictEqual(firstIdToken, newToken);
    });
  });
});
