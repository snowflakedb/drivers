---
name: snowflake-universal-driver-migration
description: Migrates a codebase from an old Snowflake driver (Python snowflake-connector-python 3.x/4.x, JDBC snowflake-jdbc 3.x/4.x, Node.js snowflake-sdk 2.x/3.x, ODBC 3.x; .NET/Go best-effort) to the new Snowflake Universal Driver (Python 5.x, JDBC snowflake-jdbc-native 5.x, Node.js snowflake-sdk 4.x, ODBC 4.x). Confirms the build/test environment with the user, discovers the behavior differences at run time from the official catalog in github.com/snowflakedb/drivers and the migration guides, and writes a grouped MIGRATION_REPORT.md. In edit mode it applies the groups the user approves, switches the dependency and runs the tests until the results match the old driver. Use when asked to upgrade/migrate a Snowflake driver or connector to the new major version / Universal Driver.
---

# Snowflake Universal Driver migration (all drivers)

The new drivers keep the old API names but run on a shared Rust core, so many differences are
**contextual**: the same call returns a different type, format, error code, default or log output.
This skill ships no list of differences: `scripts/ud_migrate.py` (Python 3.8+, stdlib only, never read it)
fetches the catalog for the exact release you migrate to, scans the code, and runs/compares the project.

**Rules**
- Call the script with any Python 3.8+ interpreter (`python3`, or `py -3` on Windows):
  `S=<skill-dir>/scripts/ud_migrate.py`. Nothing in this skill needs bash: use the script's `read` and
  `grep` instead of `cat`/`grep`/`sed`, and do not chain commands with shell operators.
- Work files live in a unique work dir `W` outside the project (the script creates it and finds it again).
  The only new file in the project is `MIGRATION_REPORT.md`. Never print credentials.
- **Stay cheap until the user chooses to edit.** Steps 1-3 run nothing from the project: no install, build,
  test or probe. The user may stop after the initial report.
- Ask the user with the agent's question tool when it has one (Claude Code: `AskUserQuestion`, up to 4
  questions per call), else in plain text. Ask only where this file says so, batched.
- Goal = same observable results on the new driver (tests, outputs, exit codes). When the new behavior is
  a "fix" (spec compliance, better type), keep the old result in code and offer the new one in the report.
- Be economical: every tool result stays in context. Read each file once, batch reads
  (`python3 $S read a b c`), put independent tool calls in one message, apply all edits in one turn, and do
  not re-print what the script already summarized. Never read `bd_details.md`, `bds.json`, guides or
  changelogs whole: `grep` them, or use `show`.

## 1. Environment (confirm with the user)
```
python3 $S env .
```
It lists build/test tool candidates (hatch, poetry, uv, pipenv, tox, pip + venv; Maven, Gradle, sbt; npm,
yarn, pnpm; dotnet; go; CMake, make) with the setup, build and test commands each would run in a clean
copy. Ask the user **one** question: which candidate is right, or what to correct (test command, extra
setup, env vars, a run command if the app writes results the tests do not cover). With no candidate or no
test command, ask how the project is tested or run. Record the answer, then continue:
```
python3 $S env . --use N [--test CMD] [--setup CMD ...] [--build CMD] [--run CMD] [--set KEY=VALUE]
```
Commands run without a shell (argv split with POSIX quoting; no pipes, `&&` or redirects). Placeholders:
`{python}` (this interpreter), `{venv_python}` (the copy's `.venv` interpreter), `{proj}` (the copy),
`{env:NAME}` (a variable from your environment).

## 2. Static analysis
```
python3 $S all .
```
**BRIEF.md** is printed: versions, where the driver is pinned, dependency findings (runtime minimum,
dropped transitive deps the code imports, packages pinning the old driver, driver imports missing from the
new package, third-party packages that can jump a MAJOR version), project files with line counts, guide
sections, and **one line per behavior difference (BD)** with scan hits inline (`<= HIT tokens @ file:line`).
BDs about features the code never mentions are collapsed; `python3 $S index --all` lists everything.

Then read, in one `read` call, the README, the build files and **every file that touches the driver or its
results** (BRIEF lists them). Small project: all source files. Output over ~30 KB is moved to a file and
costs a second read: above ~25 KB of files, split into two calls.

For each BD line in an area the code uses, decide: affected / not affected / unsure. A HIT is a lead, not a
verdict; no HIT does not clear a BD. Get the full text of all candidates in **one** call:
`python3 $S show ID ID ...` (OLD / NEW / NOTE). `python3 $S grep -i 'name' guide-*.md` finds a name in the
guides (it often states the recommended fix). Areas to walk:
- **Connection/config**: removed, renamed or ignored options; changed defaults (timeouts, autocommit,
  retries, paramstyle); auth parameter forms; config files, env vars, driver class / DSN / driver names.
- **Errors**: code matching error codes, SQLSTATEs, exception classes or message text; message format.
- **Result values** (most contextual changes): returned type per SQL type (NUMBER scale, big integers,
  FLOAT, DATE/TIME/TIMESTAMP_*, timezone, VARIANT/JSON, BINARY, NULL), value formatting, column-name case,
  metadata, row/update counts. Follow each value to where it is printed, serialized, compared or summed.
- **Binding/batches**: bind styles and types, batch return values and failure behavior, multi-statement,
  async, streaming. **File transfer**: PUT/GET result columns, compression, file permissions.
- **Logging/output**: driver logs on stdout, new warnings on stderr, strict warning modes.
- **Identity**: driver name/version strings and their parsing. **Build**: runtime minimum, extras,
  transitive deps, native/platform packages, JVM flags or files only the old driver needed.
- **Dependency-driven changes**: a new MAJOR of a third-party package the code uses (BRIEF "jump a MAJOR")
  changes that package's own behavior (types, dtypes, datetime resolution, defaults, removed APIs). Each one
  is a finding of its own (pin the old major or adapt the code).
- If the project is on an older line than the catalog compares with (BRIEF says `OLD LINE`), also check
  the breaking changes in between (link in BRIEF; JDBC 3.x: missing-import hints + 3.x guide).

Statuses: `allowed` = shipped difference; `todo` = real, may change later; `fixed` with differing text
= the "fix" can still differ from YOUR old driver; `unknown` = unreviewed (listed only when the scan hits).

A finding is **confirmed** when the BD/guide text names this exact construct (the same call, parameter form,
type or option); otherwise it is **to confirm by tests**. A BD about one form does not cover its neighbors:
a change for tuple binds says nothing about list binds. Never claim that something breaks unless a BD names
it, and never invent values (error codes, constants, option names): take them from the BD text or the guide.

## 3. Initial report, then the mode
Write `MIGRATION_REPORT.md` (template below) with every finding in one of these groups; omit empty groups:
- **G1 Dependencies and build**: the driver switch, runtime minimum, dropped transitive deps, extras,
  third-party MAJOR jumps, platform packages, ODBC driver files and names.
- **G2 Removed or renamed API**: imports, classes, methods, options, constants that no longer exist.
- **G3 Errors**: error codes, SQLSTATEs, exception classes, message text the code matches or prints.
- **G4 Result values and types**: types, formatting, precision, timezone, column names, metadata, counts.
- **G5 Config and defaults**: changed defaults, ignored options, auth parameter forms, config files.
- **G6 Logging and output**: driver output on stdout/stderr, warnings.
- **G7 Old behavior was a bug**: the new driver is arguably right; the choice is keep the old result in code
  or adopt the new one.

Tell the user in a few lines: the count per group and the most important findings, and where the report is.
If the request already said report only or apply, follow it. Otherwise ask one question: **stop here**
(report mode: done; nothing was installed or run) or **edit**.

## 4. Edit mode
1. **Per-group approval**: one question per non-empty group, all in one call when possible (4 per call):
   apply all (n) / pick findings (then one multi-select of that group's findings) / skip (report only). For
   G7: keep the old result (recommended) / adopt the new behavior / skip. The driver switch itself is not a
   question: it is the migration.
2. **Baseline** on the still unmodified project (old driver):
   ```
   python3 $S baseline .
   ```
   It runs the recorded steps in a clean copy (`W/baseline/proj`, which keeps the old driver installed) and
   records step exit codes, per-test results (JUnit XML, TRX, `go test -v`), and the files a run step
   wrote. Tests already failing here are not migration findings. If setup or build fails, fix the
   environment (`env . ...`, ask the user if unsure), not the code. Without credentials the tests may not
   be able to run: say so and continue on compile results.
3. **Apply** the approved findings and switch the dependency, in one turn. Minimal, local changes; keep the
   old observable result (format/convert explicitly) rather than relying on a new default. Pin the exact
   new version from BRIEF:
   - Python: same package `snowflake-connector-python==<5.x>`; keep extras that still exist; declare
     dependencies the code imports that the old driver pulled in; check `requires_python`.
   - JDBC: **new artifactId** `net.snowflake:snowflake-jdbc-native:<5.x>` with an OS classifier (e.g. the
     `kr.motd.maven:os-maven-plugin` extension + `${os.detected.classifier}`), or `snowflake-jdbc-native-all`
     without one. Remove `snowflake-jdbc` (both register `jdbc:snowflake:`). Fix imports via the hints.
   - Node.js: same package `snowflake-sdk`, pinned exactly (`"4.0.0-beta.0"` style; `^4` does not match a
     prerelease); check `engines.node`; never `--omit=optional`; regenerate the lockfile.
   - ODBC: the 4.x package for the platform (BRIEF lists the files); the library file, install path and
     registered driver name change: update connection strings, DSNs, `odbcinst.ini`, env/config files.
   - .NET / Go: if BRIEF shows no new release, stop and report.

## 5. Verify (repeat until identical)
```
python3 $S verify .
```
It runs the same steps on a fresh copy of the current project and prints `IDENTICAL to baseline` or the
differences: step exit codes with the failing step's error lines (compile errors, import errors), tests
newly failing, missing or skipped, result-file and run-stdout diffs, new run-stderr lines. It also prints
the driver version in the copy and third-party MAJOR version jumps between the two environments.

Each difference is a finding the static pass missed or a "to confirm" finding now confirmed. Find the cause
(`grep` `bd_details.md` / the guide for a keyword, `show`, then
`python3 $S symbols NAME... [--old]` for classes, methods, options and constants in the installed new or
old package). When unsure, **probe**: write one small script in `W` and run it with the copy's own
interpreter/tool in `W/baseline/proj` (old driver) and `W/runs/<n>/proj` (new driver). Then:
- finding in an approved group: fix it;
- finding in a skipped group: leave the code, report it;
- finding in a new group, or one the user has not seen: collect them and ask once per verify round.
Combine the edits and the next `verify` in one turn. Stop when identical, or when every remaining
difference is a declined finding or explained in the report (e.g. the printed driver version itself).

## 6. MIGRATION_REPORT.md
Write it in step 3; in edit mode update it in place at the end (status per finding, new findings, verify).
```markdown
# Migration report: <old package+version> -> <new package+version>
Sources: BD catalog <url@tag>, guide <url>. Environment: <tool; test command>. Mode: report | edit.
## Summary
<n> findings in <k> groups (<a> confirmed, <b> to confirm by tests); verification result.
## G4 Result values and types            <- one section per non-empty group, G1..G7
### F1. <short title>
- Location: `path/file.ext:line`
- What changes: old -> new behavior, as it affects THIS code
- Why: BD `<id>` / guide section / observed in verify or probe
- Fix: <change> · Confidence: high/medium/low · Found: static | compile | tests
- Status: proposed | applied | skipped by the user | confirmed, not applied
## Checked and not affected (one line each: BD id - reason)
## Decisions and open questions   <- kept-old-behavior choices, unconfirmed items, optional new options
## Verification
<not run (report mode) | IDENTICAL | differences + explanation>; driver version loaded: <x.y.z>
```

If the network or the script fails, see `references/sources.md` (where the catalog and guides live) and
`references/script.md` (all commands and options).
