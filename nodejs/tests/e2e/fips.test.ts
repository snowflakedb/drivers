import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import snowflake from 'snowflake-sdk';
import { beforeAll, describe, expect, it } from 'vitest';
import { isRunningNewDriverWithBD } from './utils/index.js';

const NODEJS_PACKAGE_DIR = fileURLToPath(new URL('../..', import.meta.url));

// Both values are checked explicitly, so a variable that is not set at all
// fails the test instead of silently expecting a non-FIPS build.
function requireIsFipsRun(): boolean {
  const value = process.env.SNOWFLAKE_TEST_NODEJS_FIPS;
  if (value === 'true') return true;
  if (value === 'false') return false;
  throw new Error(
    `SNOWFLAKE_TEST_NODEJS_FIPS must be 'true' or 'false', got ${JSON.stringify(value)}.`,
  );
}

// The driver checks Node's FIPS mode only on its first load, and this file
// has already loaded it, so the check runs in a new process.
//
// The tests do not use `--force-fips` or `--enable-fips`, because Node exits at
// startup with those flags unless an OpenSSL FIPS provider is configured. The CI
// image has no such provider today, and building one takes a long time. Instead,
// `crypto.setFips(true)` simulates FIPS mode: `getFips()` returns 1 without the
// provider being loaded.
function loadDriverInNodeFipsMode() {
  return spawnSync(
    process.execPath,
    ['-e', "require('node:crypto').setFips(true); require('snowflake-sdk');"],
    { cwd: NODEJS_PACKAGE_DIR, encoding: 'utf8', timeout: 60_000 },
  );
}

describe.skipIf(!isRunningNewDriverWithBD('BD#167'))('FIPS', () => {
  let isFipsRun: boolean;

  beforeAll(() => {
    isFipsRun = requireIsFipsRun();
  });

  it('should report isFips matching the native library build', () => {
    expect(snowflake.getFipsStatus()).toEqual({ isFips: isFipsRun });
  });

  it('should throw on load in Node FIPS mode only with a non-FIPS native library', () => {
    const child = loadDriverInNodeFipsMode();
    if (isFipsRun) {
      expect(child).toMatchObject({ status: 0, stderr: '' });
    } else {
      expect(child).toMatchObject({
        status: 1,
        stderr: expect.stringContaining(
          'Node.js runs in FIPS mode, but the Snowflake native library is not a FIPS build.',
        ),
      });
    }
  });
});
