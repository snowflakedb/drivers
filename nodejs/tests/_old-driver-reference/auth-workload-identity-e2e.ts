// Old driver test file test/auth-workload-identity-e2e.ts. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

import assert from 'assert';
import { WIP_ConnectionOptions } from '../lib/connection/types';
// NOTE:
// Using require() as we can't pull types from index.d.ts
const snowflake = require('../lib/snowflake').default;

describe('Workload Identity Authentication E2E', () => {
  const account = getValueFromEnv('SNOWFLAKE_TEST_WIF_ACCOUNT');
  const host = getValueFromEnv('SNOWFLAKE_TEST_WIF_HOST');
  const provider = getValueFromEnv('SNOWFLAKE_TEST_WIF_PROVIDER');
  const expectedUsername = getValueFromEnv('SNOWFLAKE_TEST_WIF_USERNAME');

  const connectionOptions: WIP_ConnectionOptions = {
    authenticator: 'WORKLOAD_IDENTITY',
    account,
    host,
    workloadIdentityProvider: provider as WIP_ConnectionOptions['workloadIdentityProvider'],
  };

  if (provider === 'AWS') {
    // NOTE:
    // Not an ideal test: we pass the same STS host the driver would pick on its own
    // in us-east-2. If workloadIdentityHost were ignored, this would still pass.
    //
    // A fake name would not work, even with a DNS alias:
    // * default (GetCallerIdentity): Snowflake's backend must reach that host
    // * workloadIdentityAwsUseOutboundToken=true: only the driver calls STS, but TLS
    //   still fails (cert is for the real STS name, not the alias)
    //
    // Still better than no e2e coverage: the unit tests check that the override is
    // applied, and this checks that setting it does not break a real login.
    // since-snapshot: added in b3d150df
    it('connects using a custom workloadIdentityHost', async () => {
      await connectAndVerify(
        {
          ...connectionOptions,
          workloadIdentityHost: 'sts.us-east-2.amazonaws.com',
        },
        expectedUsername,
      );
    });

    // AWS WIF supports two attestation methods: GetCallerIdentity (default) and
    // GetWebIdentityToken (enabled via workloadIdentityAwsUseOutboundToken).
    // This test covers the GetWebIdentityToken method against the dedicated
    // TEST_WIF_E2E_AWS_WITH_ISSUER Snowflake user (configured with an ISSUER). Since an EC2 instance
    // can only have one IAM role, the test impersonates a dedicated role that maps to that user.
    // since-snapshot: added in a3fe4130
    it('connects using GetWebIdentityToken', async () => {
      await connectAndVerify(
        {
          ...connectionOptions,
          workloadIdentityAwsUseOutboundToken: true,
          workloadIdentityImpersonationPath: [
            'arn:aws:iam::376129840140:role/drivers-wif-automated-tests-with-issuer',
          ],
        },
        'TEST_WIF_E2E_AWS_WITH_ISSUER',
      );
    });
  }
});

async function connectAndVerify(
  connectionOptions: WIP_ConnectionOptions,
  expectedUsername: string,
) {
  const connection = snowflake.createConnection(connectionOptions);
  await new Promise((resolve, reject) => {
    connection.connect((err?: Error) => {
      if (err) {
        reject(err);
      } else {
        resolve(null);
      }
    });
  });
  const { rows } = await new Promise<{ statement: object; rows: object[] }>((resolve, reject) => {
    connection.execute({
      sqlText: 'select current_user();',
      complete: (err: Error | null, statement: any, rows: any) => {
        if (err) {
          reject(err);
        } else {
          resolve({ statement, rows });
        }
      },
    });
  });
  assert.deepEqual(rows, [{ 'CURRENT_USER()': expectedUsername }]);
}

function getValueFromEnv(key: string) {
  const value = process.env[key];
  if (!value) {
    throw new Error(`Test requires ${key} variable to be set`);
  }
  return value;
}
