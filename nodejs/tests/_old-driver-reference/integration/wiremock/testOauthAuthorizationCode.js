// Old driver test file test/integration/wiremock/testOauthAuthorizationCode.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const assert = require('assert');
const connParameters = require('../../authentication/connectionParameters');
const AuthTest = require('../../authentication/authTestsBaseClass');
const { runWireMockAsync, addWireMockMappingsFromFile } = require('../../wiremockRunner');
const { getFreePort } = require('../../../lib/util');
const authUtil = require('../../../lib/authentication/authentication_util');
const GlobalConfig = require('../../../lib/global_config');
const { get } = require('axios');
const {
  JsonCredentialManager,
} = require('../../../lib/authentication/secure_storage/json_credential_manager');

function simulateBrowserRedirect(urlString) {
  const redirectUri = new URL(urlString);
  const url = `${redirectUri.searchParams.get('redirect_uri')}?code=9s6wFkGDOjmgNEdwJMlDzv1AwxDjDVBxiT6wVqXjG5s&state=${redirectUri.searchParams.get('state')}`;
  return authUtil.withBrowserActionTimeout(3000, get(url));
}

describe('Oauth Authorization Code authentication', function () {
  let port, authTest, wireMock, connectionOption;

  before(async () => {
    const defaultCredentialManager = new JsonCredentialManager();
    port = await getFreePort();
    wireMock = await runWireMockAsync(port);
    GlobalConfig.setCustomCredentialManager(defaultCredentialManager);
    connectionOption = {
      ...connParameters.oauthAuthorizationCodeOnWiremock,
      port: port,
      oauthAuthorizationUrl: `https://127.0.0.1:${port}/oauth/authorize`,
      oauthTokenRequestUrl: `http://127.0.0.1:${port}/oauth/token-request`,
    };
  });

  beforeEach(async () => {
    authTest = new AuthTest();
  });

  afterEach(async () => {
    await wireMock.scenarios.resetAllScenarios();
    await wireMock.mappings.resetAllMappings();
  });

  after(async () => {
    await wireMock.global.shutdown();
  });

  // since-snapshot: added in 80b390fc
  it('uses browserResponseRenderer for the OAuth callback response', async function () {
    await addWireMockMappingsFromFile(
      wireMock,
      'wiremock/mappings/oauth/authorization_code/successful_flow.json',
    );

    let capturedResponse;
    authTest.createConnection({
      ...connectionOption,
      browserResponseRenderer: () => 'Custom message',
      openExternalBrowserCallback: async (urlString) => {
        capturedResponse = await simulateBrowserRedirect(urlString);
      },
    });
    await authTest.connectAsync();

    authTest.verifyNoErrorWasThrown();
    await authTest.verifyConnectionIsUp();

    assert.ok(capturedResponse, 'expected the browser callback to receive a response');
    assert.match(capturedResponse.data, /Custom message/);
  });
});
