// Old driver test file test/integration/wiremock/testOauthRefreshToken.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const connParameters = require('../../authentication/connectionParameters');
const AuthTest = require('../../authentication/authTestsBaseClass');
const { runWireMockAsync, addWireMockMappingsFromFile } = require('../../wiremockRunner');
const { getFreePort } = require('../../../lib/util');
const GlobalConfig = require('../../../lib/global_config');
const authUtil = require('../../../lib/authentication/authentication_util');
const { get } = require('axios');
const { buildCacheKey, CacheTokenType } = require('../../../lib/authentication/cache_key_builder');
const {
  JsonCredentialManager,
} = require('../../../lib/authentication/secure_storage/json_credential_manager');
const assert = require('node:assert');

function simulateBrowserRedirect(urlString) {
  const redirectUri = new URL(urlString);
  const url = `${redirectUri.searchParams.get('redirect_uri')}?code=9s6wFkGDOjmgNEdwJMlDzv1AwxDjDVBxiT6wVqXjG5s&state=${redirectUri.searchParams.get('state')}`;
  return authUtil.withBrowserActionTimeout(3000, get(url));
}

// since-snapshot: changed in bfd7e610 (earlier version was migrated and removed from this folder)
describe('Oauth Refresh token for Autorization Code', function () {
  let accessTokenKey, refreshTokenKey, connectionOptionAuthorizationCode, authTest, port, wireMock;

  before(async () => {
    const defaultCredentialManager = new JsonCredentialManager();
    port = await getFreePort();
    wireMock = await runWireMockAsync(port);
    GlobalConfig.setCustomCredentialManager(defaultCredentialManager);
    connectionOptionAuthorizationCode = {
      ...connParameters.oauthAuthorizationCodeOnWiremock,
      port: port,
      oauthAuthorizationUrl: `https://127.0.0.1:${port}/oauth/authorize`,
      oauthTokenRequestUrl: `http://127.0.0.1:${port}/oauth/token-request`,
      clientStoreTemporaryCredential: true,
    };
    accessTokenKey = buildCacheKey({
      tokenType: CacheTokenType.OAUTH_ACCESS_TOKEN,
      oauthIdpUrl: connectionOptionAuthorizationCode.oauthTokenRequestUrl,
      snowflakeHost: connectionOptionAuthorizationCode.host,
      username: connectionOptionAuthorizationCode.username,
      role: connectionOptionAuthorizationCode.role,
    });
    refreshTokenKey = buildCacheKey({
      tokenType: CacheTokenType.OAUTH_REFRESH_TOKEN,
      oauthIdpUrl: connectionOptionAuthorizationCode.oauthTokenRequestUrl,
      snowflakeHost: connectionOptionAuthorizationCode.host,
      username: connectionOptionAuthorizationCode.username,
      role: connectionOptionAuthorizationCode.role,
    });
  });
  beforeEach(async () => {
    authTest = new AuthTest();
    await wireMock.scenarios.resetAllScenarios();
    await wireMock.mappings.resetAllMappings();
    await authUtil.removeFromCache(accessTokenKey);
    await authUtil.removeFromCache(refreshTokenKey);
  });
  afterEach(async () => {
    await wireMock.scenarios.resetAllScenarios();
    await wireMock.mappings.resetAllMappings();
    await authUtil.removeFromCache(accessTokenKey);
    await authUtil.removeFromCache(refreshTokenKey);
  });

  // since-snapshot: added in 7be3762a
  it('Surfaces error but clears access token cache on success=false with a non-oauth failure code', async function () {
    await authUtil.writeToCache(accessTokenKey, 'invalid_token');
    await authUtil.writeToCache(refreshTokenKey, 'cached_refresh_token');
    await addWireMockMappingsFromFile(
      wireMock,
      'wiremock/mappings/oauth/token_cache_and_refresh/surfaces_error_on_non_oauth_failure_code.json',
    );
    await authTest.createConnection(connectionOptionAuthorizationCode);
    await authTest.connectAsync();
    authTest.verifyErrorWasThrown('Authentication failed.');
    const accessTokenInCache = await authUtil.readCache(accessTokenKey);
    const refreshTokenInCache = await authUtil.readCache(refreshTokenKey);
    assert.strictEqual(accessTokenInCache, null);
    assert.strictEqual(refreshTokenInCache, 'cached_refresh_token');
  });

  // since-snapshot: added in 19ac15d5
  it('Restarts full flow on cold connect when only an invalid refresh token is cached', async function () {
    await authUtil.writeToCache(refreshTokenKey, 'invalid_refresh_token');
    await addWireMockMappingsFromFile(
      wireMock,
      'wiremock/mappings/oauth/token_cache_and_refresh/restarting_full_flow_on_cold_connect_refresh_token_error.json',
    );
    await addWireMockMappingsFromFile(wireMock, 'wiremock/mappings/login_request_ok.json');
    await authTest.createConnection({
      ...connectionOptionAuthorizationCode,
      openExternalBrowserCallback: simulateBrowserRedirect,
    });
    await authTest.connectAsync();
    authTest.verifyNoErrorWasThrown();
    const accessTokenInCache = await authUtil.readCache(accessTokenKey);
    const refreshTokenInCache = await authUtil.readCache(refreshTokenKey);
    assert.strictEqual(accessTokenInCache, 'new-refreshed-access-token-123');
    assert.strictEqual(refreshTokenInCache, 'new-refresh-token-123');
  });
});
