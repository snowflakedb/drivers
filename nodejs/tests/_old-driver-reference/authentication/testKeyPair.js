// Old driver test file test/authentication/testKeyPair.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

const AuthTest = require('./authTestsBaseClass');
const connParameters = require('./connectionParameters');
const snowflake = require('../../lib/snowflake').default;
const path = require('path');
const assert = require('node:assert');
const fs = require('fs').promises;

describe('Key-pair authentication', function () {
  let authTest;

  beforeEach(async () => {
    authTest = new AuthTest();
  });

  afterEach(async () => {
    await authTest.destroyConnection();
  });

  describe('Private key', function () {
    // since-snapshot: changed in d603662c (earlier version was migrated and removed from this folder)
    // was: exact message '...must be a string in pem format of type pkcs8'; now: '...must be a PEM-formatted private key.'
    it('Invalid private key format', async function () {
      const invalidPrivateKeyFormat = 'invalidKey';
      const connectionOption = {
        ...connParameters.keypairPrivateKey,
        privateKey: invalidPrivateKeyFormat,
      };
      try {
        snowflake.createConnection(connectionOption);
        assert.fail('Expected error was not thrown');
      } catch (err) {
        assert.strictEqual(
          err.message,
          'Invalid private key. The specified value must be a PEM-formatted private key.',
        );
      }
    });

    // since-snapshot: added in d603662c
    it('Successful connection using inline encrypted private key', async function () {
      const privateKey = await getFileContent(
        connParameters.snowflakeAuthTestEncryptedPrivateKeyPath,
      );
      const connectionOption = {
        ...connParameters.keypairPrivateKey,
        privateKey: privateKey,
        privateKeyPass: connParameters.snowflakeAuthTestPrivateKeyPassword,
      };
      authTest.createConnection(connectionOption);
      await authTest.connectAsync();
      authTest.verifyNoErrorWasThrown();
      await authTest.verifyConnectionIsUp();
    });
  });
});

async function getFileContent(filePath) {
  try {
    const absolutePath = path.resolve(filePath);
    return await fs.readFile(absolutePath, 'utf8');
  } catch (err) {
    throw new Error(`Error reading file: ${err.message}`);
  }
}
