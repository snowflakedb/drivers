// Old driver test file test/authentication/testOauthOktaClientCredentials.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const connParameters = require('./connectionParameters');
const AuthTest = require('./authTestsBaseClass');

describe('Okta Client Credentials authentication', function () {
  let authTest;

  beforeEach(async () => {
    authTest = new AuthTest();
  });

  afterEach(async () => {
    await authTest.destroyConnection();
  });
  // since-snapshot: changed in d603662c (earlier version was migrated and removed from this folder)
  // was: exact message '...differs from the user tied to the access token.'; now: regex without trailing period
  it('Mismatched username', async function () {
    const connectionOption = {
      ...connParameters.oauthOktaClientCredentials,
      username: 'invalidUser@snowflake.com',
    };
    authTest.createConnection(connectionOption);
    await authTest.connectAsync();
    authTest.verifyErrorWasThrown(
      /The user you were trying to authenticate as differs from the user tied to the access token/,
    );
    await authTest.verifyConnectionIsNotUp(
      'Unable to perform operation using terminated connection.',
    );
  });
});
