const connParameters = require('./connectionParameters');
const AuthTest = require('./authTestsBaseClass.js');
const authUtil = require('../../lib/authentication/authentication_util');
// since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
const { buildCacheKey, CacheTokenType } = require('../../lib/authentication/cache_key_builder');

// TODO(SNOW-4397810): `Successful connection` stays in this file.
// `should authenticate using authorization code with an Okta IdP` is skipped
// until parameters_preprod has the Okta redirect URI and authorize URL.
describe('Oauth Okta Authorization code tests', function () {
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

  it('Successful connection', async () => {
    const connectionOption = {
      ...connParameters.oauthOktaAuthorizationCode,
      clientStoreTemporaryCredential: false,
    };
    authTest.createConnection(connectionOption);
    const provideCredentialsPromise = authTest.execWithTimeout(
      'node',
      [provideBrowserCredentialsPath, 'externalOauthOktaSuccess', login, password],
      15000,
    );
    await authTest.connectAndProvideCredentials(provideCredentialsPromise);
    authTest.verifyNoErrorWasThrown();
    await authTest.verifyConnectionIsUp();
  });

  // since-snapshot: changed in d603662c (earlier version was migrated and removed from this folder)
  it('Mismatched Username', async () => {
    const connectionOption = {
      ...connParameters.oauthOktaAuthorizationCode,
      username: 'differentUsername',
      clientStoreTemporaryCredential: false,
    };
    authTest.createConnection(connectionOption);
    const provideCredentialsPromise = authTest.execWithTimeout(
      'node',
      [provideBrowserCredentialsPath, 'externalOauthOktaSuccess', login, password],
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

  // since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
  describe('Oauth Okta Authorization - token cache', async () => {
    const connectionOption = {
      ...connParameters.oauthOktaAuthorizationCode,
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
        [provideBrowserCredentialsPath, 'externalOauthOktaSuccess', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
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
        [provideBrowserCredentialsPath, 'externalOauthOktaSuccess', login, password],
        15000,
      );
      await authTest.connectAndProvideCredentials(provideCredentialsPromise);
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });
  });
});
