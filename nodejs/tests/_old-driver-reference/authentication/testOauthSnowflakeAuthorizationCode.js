// Old driver test file test/authentication/testOauthSnowflakeAuthorizationCode.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const assert = require('assert');
const connParameters = require('./connectionParameters');
const AuthTest = require('./authTestsBaseClass.js');
const authUtil = require('../../lib/authentication/authentication_util');
// since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
const { buildCacheKey, CacheTokenType } = require('../../lib/authentication/cache_key_builder');

describe('Oauth Snowflake Authorization code tests', function () {
  const provideBrowserCredentialsPath = '/externalbrowser/provideBrowserCredentials.js';
  const login = connParameters.snowflakeAuthTestOauthOktaClientId;
  const password = connParameters.snowflakeAuthTestOauthOktaPassword;
  let authTest;

  beforeEach(async () => {
    authTest = new AuthTest();
    await authTest.cleanBrowserProcesses();
  });

  afterEach(async () => {
    await authTest.destroyConnection();
  });

  describe('Oauth Snowflake Authorization code tests', async () => {
    // since-snapshot: changed in d603662c (earlier version was migrated and removed from this folder)
    // was: exact message '...differs from the user tied to the access token.'; now: regex without trailing period
    it('Mismatched Username', async () => {
      const connectionOption = {
        ...connParameters.oauthSnowflakeAuthorizationCode,
        username: 'differentUsername',
        clientStoreTemporaryCredential: false,
      };
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'internalOauthSnowflakeSuccess', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyErrorWasThrown(
        /The user you were trying to authenticate as differs from the user tied to the access token/,
      );
      await authTest.verifyConnectionIsNotUp(
        'Unable to perform operation using terminated connection.',
      );
    });
  });

  // since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
  describe('Oauth Snowflake Authorization - token cache', async () => {
    const connectionOption = {
      ...connParameters.oauthSnowflakeAuthorizationCode,
      clientStoreTemporaryCredential: true,
    };
    const oauthTokenRequestUrl =
      connectionOption.oauthTokenRequestUrl || connectionOption.accessUrl + '/oauth/token-request';
    const accessTokenKey = buildCacheKey({
      tokenType: CacheTokenType.OAUTH_ACCESS_TOKEN,
      oauthIdpUrl: oauthTokenRequestUrl,
      snowflakeHost: connectionOption.host,
      username: connectionOption.username,
      role: connectionOption.role,
    });
    const refreshTokenKey = buildCacheKey({
      tokenType: CacheTokenType.OAUTH_REFRESH_TOKEN,
      oauthIdpUrl: oauthTokenRequestUrl,
      snowflakeHost: connectionOption.host,
      username: connectionOption.username,
      role: connectionOption.role,
    });
    let firstIdToken;

    before(async () => {
      await authUtil.removeFromCache(accessTokenKey);
      await authUtil.removeFromCache(refreshTokenKey);
    });

    after(async () => {
      await authUtil.removeFromCache(accessTokenKey);
      await authUtil.removeFromCache(refreshTokenKey);
    });

    it('obtains the id token from the server and saves it on the local storage', async function () {
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'internalOauthSnowflakeSuccess', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('the token is saved in the credential manager', async function () {
      firstIdToken = await authUtil.readCache(accessTokenKey);
      assert.notStrictEqual(firstIdToken, null);
    });

    it('authenticates by token, browser credentials not needed', async function () {
      authTest.createConnection(connectionOption);
      await authTest.connectAsync();
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('opens browser again when token is incorrect', async function () {
      await authUtil.removeFromCache(accessTokenKey);
      authTest.createConnection(connectionOption);
      const provideCredentialsPromise = authTest.execWithTimeout(
        'node',
        [provideBrowserCredentialsPath, 'internalOauthSnowflakeSuccess', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });

    it('refreshes the token for credential cache key', async function () {
      const newToken = await authUtil.removeFromCache(accessTokenKey);
      assert.notStrictEqual(firstIdToken, newToken);
    });
  });
});
