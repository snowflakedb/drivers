import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { IS_RUNNING_FOR_OLD_DRIVER } from './utils/index.js';

const NODEJS_PACKAGE_DIR = fileURLToPath(new URL('../..', import.meta.url));
const { version: SDK_VERSION } = createRequire(import.meta.url)('snowflake-sdk/package.json') as {
  version: string;
};

// The driver checks the version only on its first load, and the hook must be
// registered before that, so each test loads the driver in a new process.
// The hook replaces only `@snowflake/sdk-core-<platform>/package.json`; the
// native library itself still loads from the installed package.
function loadDriverWithCorePackageJson(corePackageJson: { name: string; version: string }) {
  const script = `
    const { registerHooks } = require('node:module');
    registerHooks({
      resolve(specifier, context, nextResolve) {
        if (specifier.startsWith('@snowflake/sdk-core-') && specifier.endsWith('/package.json')) {
          return { url: 'snowflake-test:core-package.json', format: 'json', shortCircuit: true };
        }
        return nextResolve(specifier, context);
      },
      // Without this hook, require() reads the URL from resolve() as a file path and fails.
      load(url, context, nextLoad) {
        if (url === 'snowflake-test:core-package.json') {
          return { format: 'json', source: ${JSON.stringify(JSON.stringify(corePackageJson))}, shortCircuit: true };
        }
        return nextLoad(url, context);
      },
    });
    require('snowflake-sdk');
  `;
  return spawnSync(process.execPath, ['-e', script], {
    cwd: NODEJS_PACKAGE_DIR,
    encoding: 'utf8',
    timeout: 10_000,
  });
}

describe.skipIf(IS_RUNNING_FOR_OLD_DRIVER)('Native library version check', () => {
  it('should load when the native library has the snowflake-sdk version', () => {
    const child = loadDriverWithCorePackageJson({
      name: '@snowflake/sdk-core-fips-linux-x64-gnu',
      version: SDK_VERSION,
    });
    expect(child).toMatchObject({ status: 0, stderr: '' });
  });

  it('should throw on load when the native library has a different version than snowflake-sdk', () => {
    const child = loadDriverWithCorePackageJson({
      name: '@snowflake/sdk-core-fips-linux-x64-gnu',
      version: '0.0.1',
    });
    expect(child).toMatchObject({
      status: 1,
      stderr: expect.stringContaining(
        `Error: snowflake-sdk ${SDK_VERSION} needs @snowflake/sdk-core-fips-linux-x64-gnu of the same version, but 0.0.1 is installed.`,
      ),
    });
  });
});
