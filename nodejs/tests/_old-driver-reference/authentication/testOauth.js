// Old driver test file test/authentication/testOauth.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const connParameters = require('./connectionParameters');
const AuthTest = require('./authTestsBaseClass');

describe('Oauth authentication', function () {
  let authTest;

  beforeEach(async () => {
    authTest = new AuthTest();
  });

  afterEach(async () => {
    await authTest.destroyConnection();
  });
  // since-snapshot: changed in 95355341 (earlier version was migrated and removed from this folder)
  // was: exact message 'Invalid OAuth access token. '; now: regex /Invalid OAuth access token/
  it('Invalid token', async function () {
    const connectionOption = { ...connParameters.oauth, token: 'invalidToken' };
    authTest.createConnection(connectionOption);
    await authTest.connectAsync();
    authTest.verifyErrorWasThrown(/Invalid OAuth access token/);
    await authTest.verifyConnectionIsNotUp(
      'Unable to perform operation using terminated connection.',
    );
  });
});
