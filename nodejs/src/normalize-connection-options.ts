import type { ConnectionOptions } from './public-types/index.js';
import { coreNormalizeConnectionOptionKey } from './core/index.js';

/**
 * Converts snake_case connection option keys, such as a parsed `connections.toml`
 * entry, into the camelCase keys of {@link ConnectionOptions}. `user` becomes
 * `username` and `private_key_file` becomes `privateKeyPath`. Keys that are not
 * lowercase snake_case pass through unchanged, and `undefined` values are dropped.
 *
 * When two input keys resolve to the same option, the one that comes first in
 * the object wins.
 */
export function normalizeConnectionOptions(options: Record<string, unknown>): ConnectionOptions {
  const normalized = new Map<string, unknown>();
  for (const [key, value] of Object.entries(options)) {
    if (value === undefined) {
      continue;
    }
    const target = coreNormalizeConnectionOptionKey(key);
    if (!normalized.has(target)) {
      normalized.set(target, value);
    }
  }
  return Object.fromEntries(normalized);
}
