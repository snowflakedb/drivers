# Old Driver Test Reference

This folder is a snapshot of tests from the original
[snowflake-connector-nodejs](https://github.com/snowflakedb/snowflake-connector-nodejs) driver
(commit `415160294a48087b18b0a70bb09534078fe4afac`), updated with the tests the old driver
added or changed up to `b680f1b90869a7f107951f4ea20b2d6c782f84ae` (2026-11-03).

These tests are kept as a reference for migration — they are **not** run as-is.

## Tests added or changed after the snapshot

The update to `b680f1b9` did not restore anything that was already migrated and removed:

- Files that are still here were three-way merged (old at snapshot, this folder, old at `b680f1b9`),
  so tests removed from this folder stay removed.
- Files that were deleted from this folder after their tests were migrated are **not** brought
  back. If the old driver added or changed tests in such a file after the snapshot, the file is
  recreated with only those tests. A few are restored whole or with whole describes; the first line
  of the file and [`MIGRATION_PLAN.md`](./MIGRATION_PLAN.md) say so.
- Files that are new in the old driver after the snapshot are added whole, without per-test
  comments.

In files that existed at the snapshot, every test, describe, table row and helper that a commit in
`415160294a..b680f1b9` added or changed has a comment above it. Imports are not marked. The comment
is one of:

- `// since-snapshot: added in <sha>`, optionally followed by `, changed in <sha>, ...`
- `// since-snapshot: changed in <sha>, ...`: the earlier version is still in this file (three-way
  merged).
- `// since-snapshot: changed in <sha> (earlier version was migrated and removed from this folder)`
- `// since-snapshot: changed in <sha> (earlier version was removed from this folder, #1318)`: the
  file was removed by #1318 as not slated for migration.
- `// since-snapshot: changed in <sha> (callback style converted to async/await)`

A `// was: ...` line under the comment describes the earlier version. A marked describe means its
setup (hooks, shared variables, describe-level code) changed; its tests are marked only when they
changed too. The SHAs come from `git blame 415160294a..b680f1b9` in the old driver, plus commits
that only deleted lines; an edit that a later commit replaced is not listed. A change that only
deleted code (for example the proxy helpers `7bff3694` removed from `integration/connectionOptions.js`
and `integration/testUtil.js`) leaves nothing to mark. Search for `since-snapshot` to list them.

The old driver deleted `test/integration/wiremock/testExternalBrowserSsoUrlError.ts` (replaced by
`test/integration/wiremock/testExternalBrowser.ts`, commit `80b390fc`) and its `system_test/`
folder (commit `7bff3694`; not part of the original snapshot). Neither is kept here.
`wiremockRunner.js` was in the original snapshot (`a68f40da5`, #1106); #1318 (`1c11cb5ed`) removed
it as a helper, and it stays removed although the old driver changed it after the snapshot.

## Why migrate?

The original test suite has several problems:

- Uses **Mocha** — we use **Vitest**.
- Written in **JavaScript** — we use **TypeScript**.
- Many tests mock driver internals instead of testing real end-to-end behavior.
- Test classification is inconsistent: some "unit" tests are really E2E, and most "integration" tests should be E2E.
- Most unit tests cover logic that should be (or already is) covered by `sf_core`.

## How it works

Migrated tests live in `tests/e2e/` and run against **both** drivers via two Vitest projects:

| Script | Vitest project | Driver |
|---|---|---|
| `npm run test:e2e` | `e2e` | new SDK (`src/index.ts`) |
| `npm run test:e2e-old-driver` | `e2e-old-driver` | `snowflake-sdk` package |

The `e2e-old-driver` project sets `SNOWFLAKE_NODEJS_E2E_USE_OLD_DRIVER=1`; shared helpers in `tests/e2e/utils/` use this to swap the underlying SDK at runtime.

CI runs both via `.github/workflows/test-nodejs.yml`.

## Migration plan

### Phase 1 — E2E test migration

1. Triage each test file to determine if it should become an E2E test.
2. Migrate using the `/migrate-nodejs-test @<file>` command, defined at
   [`.cursor/commands/migrate-nodejs-test.md`](../../../.cursor/commands/migrate-nodejs-test.md).
3. Verify the migrated test passes against both drivers.
4. Delete the original test file from this folder.

### Phase 2 — Unit / integration test review

1. Review remaining unit and integration tests.
2. Check whether the behavior they cover already exists in `sf_core` tests.
   - If covered — drop the test.
   - If not covered — migrate the test or its underlying behavior into `sf_core`.
3. Remove each resolved test file from this folder.

### Done

Once every test has been migrated or dropped, **delete this folder entirely**.
