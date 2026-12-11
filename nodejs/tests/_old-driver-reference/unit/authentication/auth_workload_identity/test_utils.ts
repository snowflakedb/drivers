// Old driver test file test/unit/authentication/auth_workload_identity/test_utils.ts. Added in full from b680f1b9 on 2026-12-03: UD deleted it earlier after migrating it in its old shape; the old commits since the snapshot changed it.
import assert from 'assert';

// since-snapshot: changed in cdfb5b34 (earlier version was migrated and removed from this folder)
export const AWS_REGION = 'test-region';
export const AWS_CREDENTIALS = {
  accessKeyId: 'test',
  secretAccessKey: 'test',
  sessionToken: 'test',
};
// since-snapshot: added in cdfb5b34
export const AWS_WEB_IDENTITY_TOKEN = 'fake.jwt.token-for-testing-only';

// since-snapshot: changed in a3fe4130, c5286305 (earlier version was migrated and removed from this folder)
export function assertAwsAttestationToken(
  token: string | null | undefined,
  region: string,
  expectedAuthority = `sts.${region}.amazonaws.com`,
) {
  if (!token) {
    assert.fail('Token is empty');
  }
  const decodedToken = JSON.parse(atob(token));
  const parsedUrl = new URL(decodedToken.url);
  assert.strictEqual(parsedUrl.host, expectedAuthority);
  assert.strictEqual(parsedUrl.searchParams.get('Action'), 'GetCallerIdentity');
  assert.strictEqual(parsedUrl.searchParams.get('Version'), '2011-06-15');
  assert.strictEqual(decodedToken.method, 'POST');
  assert.deepStrictEqual(Object.keys(decodedToken.headers), [
    'host',
    'x-snowflake-audience',
    'x-amz-date',
    'x-amz-security-token',
    'authorization',
  ]);
  assert.strictEqual(decodedToken.headers.host, expectedAuthority);
  assert.strictEqual(decodedToken.headers['x-snowflake-audience'], 'snowflakecomputing.com');
}
