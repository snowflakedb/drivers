import { onTestFinished, vi } from 'vitest';
import { IS_RUNNING_FOR_OLD_DRIVER, snowflake } from './index.js';

// Cleanup restores only the keys this call stubbed. A vi.unstubAllEnvs() here would also
// undo the stubs a describe sets in beforeAll.
export function stubEnv(vars: Record<string, string | undefined>): void;
export function stubEnv(name: string, value?: string): void;
export function stubEnv(
  nameOrVars: string | Record<string, string | undefined>,
  value?: string,
): void {
  const vars = typeof nameOrVars === 'string' ? { [nameOrVars]: value } : nameOrVars;
  for (const [name, val] of Object.entries(vars)) {
    const previous = process.env[name];
    vi.stubEnv(name, val);
    onTestFinished(() => {
      vi.stubEnv(name, previous);
    });
  }
}

// NODE_TLS_REJECT_UNAUTHORIZED=0 stops Node from rejecting the certificate. The new driver maps
// that to tls_skip_verify, which also skips revocation. The old driver still runs OCSP.
export function acceptUntrustedHttps(): void {
  stubEnv('NODE_TLS_REJECT_UNAUTHORIZED', '0');
  if (IS_RUNNING_FOR_OLD_DRIVER) {
    snowflake.configure({ disableOCSPChecks: true });
    onTestFinished(() => {
      snowflake.configure({ disableOCSPChecks: false });
    });
  }
}
