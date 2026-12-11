// Old driver test file test/unit/connection/normalize_connection_options_test.ts. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.

import assert from 'assert';
import { normalizeConnectionOptions } from '../../../lib/connection/normalize_connection_options';

describe('normalizeConnectionOptions', function () {
  // since-snapshot: changed in c5286305 (earlier version was migrated and removed from this folder)
  // was: no workload_identity_host input/output; now also maps workload_identity_host -> workloadIdentityHost
  it('handles single-word and multi-word keys', function () {
    assert.deepStrictEqual(
      normalizeConnectionOptions({
        account: 'testaccount',
        warehouse: 'wh',
        database: 'db',
        schema: 'sc',
        role: 'rl',
        private_key_pass: 'snakepass',
        oauth_client_id: 'myid',
        client_session_keep_alive: true,
        workload_identity_provider: 'AWS',
        workload_identity_host: 'sts.sc2s.sgov.gov',
      }),
      {
        account: 'testaccount',
        warehouse: 'wh',
        database: 'db',
        schema: 'sc',
        role: 'rl',
        privateKeyPass: 'snakepass',
        oauthClientId: 'myid',
        clientSessionKeepAlive: true,
        workloadIdentityProvider: 'AWS',
        workloadIdentityHost: 'sts.sc2s.sgov.gov',
      },
    );
  });
});
