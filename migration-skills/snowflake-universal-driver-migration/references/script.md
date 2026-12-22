# `scripts/ud_migrate.py` reference

Python 3.8+, standard library only, on Linux, macOS and Windows; no command needs a shell. Network: GitHub
(api + raw), PyPI, npm, Maven Central, sfc-repo, docs.snowflake.com. Honors `HTTPS_PROXY`; uses
`GITHUB_TOKEN`/`GH_TOKEN` if set (never printed) and falls back to the `gh` CLI, then to an anonymous sparse
`git clone` of the public repo.

Work dir `W`: `env` without options (or `all`, when no work dir is recorded) creates a fresh unique dir with
mkdtemp (`<tmp>/ud-migration-<name>-XXXX`) and records it in a per-user state dir (`$XDG_CACHE_HOME` or
`~/.cache`, `%LOCALAPPDATA%` on Windows: `ud-migration/<hash of the project path>.last`). The other commands
find it from there, or use the cwd if it is a work dir; either must be owned by the current user and not
writable by others. `--out DIR` overrides.

| Command | Writes to `W` | What it does |
|---|---|---|
| `env PROJECT` | `env_candidates.json` | Lists build/test tool candidates with the setup, build and test commands and the env vars each needs, numbered for `--use`. Reads files only |
| `env PROJECT --use N [--setup CMD ...] [--build CMD] [--test CMD] [--run CMD] [--set K=V]` | `env.json` | Records the confirmed environment: candidate N with corrections, or only the given commands. An empty value drops a step; `--set K=` removes a variable. Needs a test or a run command |
| `all PROJECT` | everything below + `BRIEF.md` (printed) | detect, fetch, deps, scan, then the brief: versions, pins, environment, dependency findings, project inventory, guide sections, one line per BD with scan hits inline, collapsed unused-feature BDs, hotspots. Runs nothing from the project |
| `baseline PROJECT` | `baseline/` (`proj/`, `<step>.stdout.txt`/`.stderr.txt`, `meta.json`, `tests.json`) | Copies the project (git tracked + untracked-not-ignored files, else everything but deps/build dirs) and runs the `env.json` steps there: setup, build, test, run. A failed setup or build step stops the run. Records step exit codes, per-test results and the files the run wrote. The copy keeps the old driver installed for probes |
| `verify PROJECT` | `runs/<n>/` | The baseline's steps on a fresh copy of the current project; prints `IDENTICAL to baseline` or the differences: step exit codes and the failing step's error lines, tests newly failing / missing / skipped, result-file and run-stdout diffs, new run-stderr lines (paths normalized; lockfiles, binaries and build/generated files ignored); the driver version found in the copy; MAJOR version jumps of installed third-party packages |
| `symbols NAME... [--old] [-i]` | - | Finds classes, functions, options and constants by name in the driver package installed in the last `verify` copy (or the baseline copy with `--old`): Python sources, TypeScript `.d.ts` typings, the JDBC jar (`javap -public`; a matching class prints its members) |
| `show ID... [--full] [--rationale]` | - | Text of BDs (`types/foo`, `foo`, `BD#12`, `12`); long fields are cut at ~900 chars unless `--full` |
| `index [--all]` | - | Reprints BRIEF.md, or the full one-line index of every real BD (`bd_index.md`) |
| `read FILE[:A-B]...` | - | Prints files or line ranges (numbered); a relative path not found from the cwd is read from `W` |
| `grep PATTERN [PATH...] [-i] [--limit N]` | - | Regex search, `file:line: text`; default: the `*.md` digests and guides in `W`; a dir is searched recursively |
| `detect PROJECT` | `detect.json` | Finds the driver in requirements*/pyproject/setup/Pipfile, pom.xml (resolves `${prop}`), Gradle/sbt, package.json (+lock, node_modules), *.csproj/packages.config, go.mod, ODBC driver names/paths in any config or source file; newest new-driver release on the registry |
| `fetch [--driver D] [--new-version V] [--ref R] [--bd-source P] [--no-guides]` | `bd_index.md`, `bd_details.md`, `bd_unknown.md`, `bds.json`, `changelog-new.md`, `troubleshooting.md`, `guide-*.md` | Resolves the release tag `<prefix>/<V>` (closest older tag if missing, `main` last), downloads and parses every BD yaml, classifies entries (real = allowed/todo; check = fixed-but-text-differs or unknown; fixed and "same as old" dropped), converts guides from HTML to text (release notes: this year's page, else last year's) |
| `deps PROJECT` | `deps.md` | Registry metadata old vs new: runtime requirement, third-party packages whose upper bound the new driver lifts (a MAJOR jump on a fresh install), dropped/added deps and extras, engines/optional native deps, POM deps, ODBC package files. Flags imports of dropped deps the project does not declare, packages pinning the driver below the new major, and driver imports absent from the new package (reads the jar/wheel central directory via HTTP Range) |
| `scan PROJECT [--real-only]` | `scan.md` | Matches identifiers named in each BD (backticked code, camelCase, snake_case, dotted names, 6-digit vendor codes, SQLSTATEs, option keys) against code tokens; lists hotspots |
| `doc URL` | `guide-*.md` | Any docs page as compact text + heading line numbers |

Step commands (`env.json`) are split with POSIX quoting (on Windows a backslash stays a path character) and
run without a shell, with stdin closed and a per-step `--timeout` (default 1500 s). A bare program name is
looked up on `PATH` (with `PATHEXT` on Windows); a path such as `./mvnw` or `.\gradlew.bat` is relative to
the copy. Placeholders in commands and env values: `{python}` (the interpreter running the script),
`{venv_python}` (`.venv/bin/python` or `.venv\Scripts\python.exe` in the copy), `{proj}` (the copy),
`{junit}` (`<copy>/.ud-junit`), `{env:NAME}` (a variable from the caller's environment). Python candidates
set `PYTEST_ADDOPTS` to write JUnit XML there, and keep tool envs inside the copy (`HATCH_DATA_DIR`,
`POETRY_VIRTUALENVS_IN_PROJECT`, `PIPENV_VENV_IN_PROJECT`) so `symbols` and the version comparison find them.

Limits: the scan finds names, not semantics; contextual differences need the review in SKILL.md step 2.
Collapsing is by BD title keywords vs words in the code; high-impact entries are never collapsed. Without
per-test results (no JUnit XML, TRX or `go test -v` output), tests are compared by exit code, plus a diff of
their output with durations removed. `verify` compares text outputs only and ignores lockfiles; outputs
written outside the project dir are not seen (compare those yourself). ODBC versions are not detected from
binaries; read the configured library path or query `SQL_DRIVER_VER`.
