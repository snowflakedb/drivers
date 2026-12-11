# CI Test Matrix

Pairwise test matrix generation for ODBC, ODBC reference-driver, Python,
rust-core (`sf_core`), and rust-core FIPS smoke-test CI.

The generator combines a coverage **model** (which combinations exist) with a
**mapping** (CI metadata for each combination) consumed by the
`load-{odbc,python,core,fips}-matrix` jobs in
`.github/workflows/`.

## Layout

```
ci/test_matrix/
├── generate_matrix.py     pairwise generator + CLI entry points
├── models/                Python coverage modules (one per driver)
│   ├── __init__.py        schema documentation
│   ├── odbc.py
│   ├── odbc_reference.py  released ODBC driver lanes (_test-odbc-reference.yml)
│   ├── python.py
│   ├── core.py
│   └── core_fips.py
├── mappings/              (OS, Arch) → CI metadata lookups
│   ├── shared.py          GHA_RUNNER (used by all drivers)
│   ├── odbc.py            ODBC_PLATFORM
│   ├── odbc_reference.py  ODBC_REFERENCE_PLATFORM
│   ├── python.py          PYTHON_PLATFORM, SDIST_PY
│   ├── core.py            CORE_PLATFORM
│   └── core_fips.py       CORE_FIPS_PLATFORM
├── test_generate_matrix.py
└── generated/             gitignored; written at workflow runtime
```

**Models** (`models/*.py`) declare parameters, constraints, and the explicit
`PR_CELLS` + `JSON_CELLS` sections — the *combinatorial* shape of the matrix.
Each module exposes four top-level names (`PARAMS`, `CONSTRAINTS`, `PR_CELLS`,
`JSON_CELLS`) and two optional ones (`MERGE_QUEUE_CELLS`, `MERGE_VALID`) —
see `models/__init__.py` for the schema. **Mappings**
(`mappings/*.py`) translate each `(OS, Arch)` cell into concrete CI fields:
runner label, driver/wheel artifact name, cargo flags, msvc_arch,
vcpkg_triplet, etc. The generator joins both at runtime;
`validate_mappings()` fails loud if a model allows an `(OS, Arch)` pair that
no mapping covers.

## Trigger levels

Each emitted row carries a `trigger_level`. Levels are cumulative except for `merge_queue`.

| Level         | When it runs                              | Coverage                                                                          |
|---------------|-------------------------------------------|-----------------------------------------------------------------------------------|
| `pr`          | Every PR (`pull_request`)                 | Explicit `PR_CELLS` only                                                          |
| `merge_queue` | Merge queue (`merge_group`) — **non-cumulative** | `MERGE_QUEUE_CELLS` only (fast, explicit gate; PR_CELLS do NOT run here) |
| `merge`       | Push to `main` (`push`)                   | `pr` + `merge_queue` + pairwise cover (full cumulative set)                      |
| `nightly`     | Scheduled nightly run (`schedule`)        | All valid combinations                                                            |

**Precedence within the merge set.** Trigger assignment is first-match:
1. `PR_CELLS` → `trigger_level="pr"` (cumulative; appears at every scope).
2. `MERGE_QUEUE_CELLS` → `trigger_level="merge_queue"` (non-cumulative; only at `merge_group`).
3. Pairwise → `trigger_level="merge"` (auto-generated; only at push-to-main and nightly).
4. Everything else → `trigger_level="nightly"`.

**Non-cumulative `merge_queue` semantics.** `filter_active("merge_queue")` returns **only**
rows with `trigger_level == "merge_queue"` (MERGE_QUEUE_CELLS). PR_CELLS do not run at the
merge queue. Push-to-main (`filter_active("merge")`) is still cumulative and includes all
three lower levels.

**Fallback.** If a model defines no `MERGE_QUEUE_CELLS`, `filter_active("merge_queue")`
falls back to returning PR_CELLS, preserving backward compatibility.

`MERGE_QUEUE_CELLS` entries are also excluded from the pairwise candidate pool so the
greedy solver never redundantly selects a cell that is already explicitly pinned.

**Pairwise cover (the "merge" set).** A minimal set of rows in which every
(parameter A value, parameter B value) pair appears together at least once,
across every pair of parameters. With *n* parameters of size *k*, full
coverage is *kⁿ* combinations; pairwise is roughly *k²* — orders of
magnitude smaller, while still catching any bug that depends on a
two-parameter interaction. A model can further restrict the pairwise pool
via the optional `MERGE_VALID` block-list (see *Restrict a combo to
nightly only* below) — useful when a lane is too expensive for the merge
queue but should still run at nightly.

Concretely, for `odbc.py` the parameter space is OS×Arch×Cloud. After
applying the constraints (e.g. macOS only on arm, ubuntu only on x64), 12
combinations are valid. The pairwise solver picks 4 of those — every (OS,
Arch), (OS, Cloud), and (Arch, Cloud) value combination is exercised at
least once across those 4 rows. The remaining 8 combinations only run at
`nightly`. Bugs that only appear at three- or four-way interactions (e.g.
only on macOS-arm-aws-py3.13) are not guaranteed to surface at `merge`.

GHA picks the level from `GITHUB_EVENT_NAME` (`pull_request` → pr,
`merge_group` → merge_queue, `push` → merge, `schedule` → nightly).

The Python and Rust coverage reported to Codecov uses the PR coverage cells
at every eligible scope, rather than combining a different set of cells on
`main` and on PRs. Rust's population includes only coverage-producing
Linux/macOS cells, not Windows or FIPS jobs.
Successful scheduled or manually dispatched main nightlies also publish the
full coverage population to `python-nightly` and `rust-core-nightly`, with
separate completeness manifests. Rust freezes its PR-comparable report
before scheduled-only tests add coverage to the nightly report.
See [Code coverage](../COVERAGE.md) for the comparison, baseline and rollout
details.

### Forcing a higher scope on a PR

Apply one of these labels to a PR. Adding the label re-triggers the
workflow automatically (no commit required) at the upgraded scope:

| Label                   | Effect                                                                         |
|-------------------------|--------------------------------------------------------------------------------|
| `ci:scope-merge-queue`  | Run exactly what the merge queue runs (MERGE_QUEUE_CELLS only). Useful for testing merge_group behaviour on a PR. |
| `ci:scope-merge`        | Run the full push-to-main set (`pr` + `merge_queue` + pairwise cover).         |
| `ci:scope-nightly`      | Run every constraint-valid combination.                                        |

Labels can only upgrade scope — they never downgrade an event's level.
`detect-changes` still gates which drivers run, so labeling a Python-only
PR with `ci:scope-merge` runs Python tests at merge scope and leaves the
ODBC and core test jobs skipped.

The `odbc_reference` model has no cloud or JSON axis. Every lane is a PR cell,
so PR, push-to-main and nightly run all four lanes; the merge queue runs only
`MERGE_QUEUE_CELLS` (macOS + iODBC).

The `core_fips` model runs smoke tests on Linux GNU x86_64/aarch64, macOS
x86_64/arm64, and Windows x64 MSVC. Linux and Windows are PR cells (and
therefore also run on pushes to main and nightly). Both macOS hosts are
nightly-only (`MERGE_VALID` keeps them out of the pairwise merge cover).
The merge queue runs only Linux x86_64.

Python has no macOS PR or merge-queue cell. Both macOS hosts (arm on
`macos-latest` and x64 on `macos-15-intel`) are nightly-only.

Adding a scope-up label cancels the in-flight run (via the workflow's
`concurrency` group) and starts a fresh one at the upgraded scope. This
re-runs cells that already ran at the lower scope — see the
`scope-label-gate` job in `.github/workflows/driver-status.yml` for the
full filter. Adding any other label (e.g. an auto-applied `python` or
`shared` tag) does not disturb in-flight runs.

Removing a scope-up label is silently a no-op — the workflow does not
re-trigger, and the in-flight run keeps the upgraded scope it computed
when the label was added. The next push reverts to the default scope.

## Editing the matrix

After any edit, run `python ci/test_matrix/generate_matrix.py --all` and
review the diff in `ci/test_matrix/generated/` (it's gitignored, so the diff
is local-only — used only to sanity-check the change). Tests live in
`test_generate_matrix.py`; run `python -m pytest ci/test_matrix/`.

### Add a PR cell

Append a dict to `PR_CELLS` in the relevant `models/<driver>.py`. Every
declared parameter must be present (the loader validates this), and the
combination must satisfy every constraint — a violating cell warns at
generate time and is silently dropped from the output.

### Add a merge-queue cell

Append a dict to `MERGE_QUEUE_CELLS` in the relevant `models/<driver>.py`
to pin a cell that always runs in the merge queue but not on every PR.
Same completeness rule as `PR_CELLS`.

```python
MERGE_QUEUE_CELLS = [
    # windows-arm: one explicit cloud at merge scope — azure is fastest.
    {"OS": "windows", "Arch": "arm", "Cloud": "azure"},
]
```

`MERGE_QUEUE_CELLS` entries bypass `MERGE_VALID` (they are unconditional at
merge level) and are excluded from the pairwise candidate pool (so the solver
does not also select them, creating duplicate rows). If a cell appears in
both `PR_CELLS` and `MERGE_QUEUE_CELLS`, `PR_CELLS` wins and the cell runs
at PR scope. Use `MERGE_VALID` to complement `MERGE_QUEUE_CELLS` by blocking
other variants of the same lane from pairwise:

```python
def merge_valid(c):
    # Cap windows-arm to one cloud at merge; MERGE_QUEUE_CELLS pins azure.
    if c["OS"] == "windows" and c["Arch"] == "arm":
        if c["Cloud"] != "azure": return False
    return True
```

### Add a constraint

Each model declares a single `is_valid(c)` block-list function in
`models/<driver>.py`: every `if` line names a forbidden combo with positive
`==` matching and `return False`; the function falls through to `return True`
for everything else.

```python
def is_valid(c):
    if c["OS"] == "windows" and c["Arch"] == "arm":
        # No pyarrow win_arm64 wheel.
        if c["HatchEnv"] == "test-pandas": return False
    return True


CONSTRAINTS = [is_valid]
```

To add a new restriction, append an `if ...: return False` line with a
`# comment` explaining the real-world reason (no upstream wheel, runner
unavailable, etc.). Block-list semantics mean **new PARAMS values are
accepted automatically** — adding `"3.15"` to `PARAMS["PyVersion"]`
extends the matrix without touching `is_valid`.

The shape is enforced by `BlockListShapeTests` in
`test_generate_matrix.py`: every `return` must be a `False`/`True` bool
literal (no `return <expression>`), and `return True` may appear only as
the final statement of `is_valid`. This blocks the two accidental drift
patterns: allow-list creep (`return c["X"] in (...)`) and early
`return True` short-circuits.

### Restrict a combo to nightly only (`MERGE_VALID`)

Append a predicate to `MERGE_VALID` in `models/<driver>.py` to keep a combo
out of the merge-queue pairwise pool while still exercising it at nightly.
Same block-list shape and `True = keep` semantics as `is_valid`, but the
predicate runs **only inside the pairwise pass**:

* Combos rejected by `MERGE_VALID` do **not** appear at `pr` or `merge`.
* Combos rejected by `MERGE_VALID` **do** still appear at `nightly` (the
  full constraint-valid cartesian product is unchanged).
* Cells listed in `PR_CELLS` always run at `pr` (and therefore at `merge`
  cumulatively), regardless of `MERGE_VALID`.
* Mapping coverage is unchanged: `validate_mappings` runs over the full
  set, so a `MERGE_VALID`-blocked combo whose `(OS, Arch)` is missing from
  the mapping tables still raises loud.

```python
def merge_valid(c):
    if c["OS"] == "macos":
        # Limited macOS runner availability — defer to nightly.
        if c["Arch"] == "arm": return False
        if c["Arch"] == "x64":
            if c["Cloud"] != "aws":      return False
            if c["PyVersion"] != "3.13": return False
            if c["HatchEnv"] != "test":  return False
    return True


MERGE_VALID = [merge_valid]
```

Use this when a lane's runner cost or scarcity (e.g. `macos-15-intel`)
makes it unsuitable for every-MQ-run execution but you still want nightly
to catch interaction bugs. To trim merge-queue load, prefer pinning a
single representative combo to keep pairwise meaningful — blocking an
entire OS lane drops all `(OS, X)` pair coverage at merge.

### Reordering `PARAMS`

`PARAMS` order affects which specific cells land in the merge-level
pairwise cover (greedy tie-breaking is "first wins" over
`itertools.product`-order candidates). Coverage and row content are
order-independent, and nightly stays the full constraint-valid cartesian
product, but the merge cell selection shifts. Pick an order and keep it
stable; the existing `OS, Arch, Cloud, …` convention is fine — don't
shuffle it without a reason.

### Add a JSON `result_format` variant

Append a dict to `JSON_CELLS["pr"]` / `JSON_CELLS["merge_queue"]` /
`JSON_CELLS["merge"]` / `JSON_CELLS["nightly"]` in the model file. Each
listed row gets duplicated with `result_format="json"` at the named trigger
level. `merge_queue` JSON rows follow the `MERGE_QUEUE_CELLS` semantics: they
run at `merge_group` and, cumulatively, at push-to-main and nightly, but not
on PRs. `core.py` has no
JSON axis (sf_core's JSON coverage runs through ODBC and Python). The total
merge-level JSON count is pinned by `JsonVariantRegressionTests`.

### Add a new platform lane (existing driver)

1. **Model** — add the OS/Arch values to `PARAMS` in `models/<driver>.py`.
   Add constraints if the new lane only supports a subset of clouds, py
   versions, etc.
2. **Mapping** —
   - If the `(OS, Arch)` pair is new across drivers, add it to `GHA_RUNNER`
     in `mappings/shared.py`.
   - Add a row to `mappings/<driver>.py`'s `<DRIVER>_PLATFORM` dict with all
     fields the driver needs (`driver_lib` + `driver_artifact` for ODBC,
     `wheel_artifact` + `wheels` for Python, `cargo_flags` + `coverage` +
     `cache_key` for core; see existing rows).
3. If ODBC and the lane should produce a built artifact, add a matching
   `build_odbc_driver` matrix entry in `.github/workflows/test-odbc.yml` and
   set `driver_artifact` to that artifact's name. Same for Python wheels via
   `_build-python-wheels.yml`.
4. Regenerate and run pytest. `validate_mappings()` will refuse if any
   required mapping field is missing.

### Add a new driver

1. Create `models/<new>.py` exposing `PARAMS`, `CONSTRAINTS`, `PR_CELLS`, and
   `JSON_CELLS` (and optionally `MERGE_VALID`); see `models/__init__.py` for
   the schema.
2. Create `mappings/<new>.py` with `<NEW>_PLATFORM` (or whatever the driver
   needs); re-export it from `mappings/__init__.py`.
3. In `generate_matrix.py`, add a `_build_<new>_row` builder and route to it
   from `generate()`. Extend `validate_mappings()` to enforce the new
   driver's required fields.
4. Add the driver name to the `--driver` choices in `main()`. Add a
   `load-<new>-matrix` job and a consumer job in
   `.github/workflows/test-<new>.yml`.

## CLI

```
python ci/test_matrix/generate_matrix.py [--driver odbc|odbc_reference|python|core|core_fips|dotnet | --all]
python ci/test_matrix/generate_matrix.py --driver <D> --event <NAME> --emit-active
```

| Flag                    | Description                                                                |
|-------------------------|----------------------------------------------------------------------------|
| `--driver <D>`          | Generate `<D>-gha.json` for one driver.                                    |
| `--all`                 | Regenerate every driver in one shot.                                       |
| `--event <NAME>`        | GHA event name for `--emit-active` / `--emit-build-targets` / `--emit-build-matrix`. |
| `--emit-active`         | Print `matrix=<json>` for rows active at the level implied by `--event`.   |
| `--emit-build-targets`  | Print `targets=<json>` for wheel-build targets active at the level implied by `--event`. Python only. |
| `--emit-build-matrix`   | Print `matrix=<json>` for the driver-build GHA `include:` array active at the level implied by `--event`. ODBC only. |

`--driver` and `--all` are mutually exclusive. `--emit-active`,
`--emit-build-targets`, and `--emit-build-matrix` each require both
`--driver` and `--event`, and are mutually exclusive with each other.

The `--emit-build-targets` mode (Python) walks the active test matrix,
finds rows with a `wheel_artifact`, and emits the JSON shape consumed by
`_build-python-wheels.yml`'s `targets:` input
(`{"linux_x86": ["3.13"], "macos_arm": ["3.12"], …}`). Sdist-only py
versions (`SDIST_PY`) are skipped because their rows carry no
`wheel_artifact`. The translation `(OS, Arch) → cibw_key` lives in
`PYTHON_PLATFORM`'s `cibw_key` field.

The `--emit-build-matrix` mode (ODBC) walks the active test matrix, finds
rows with a `driver_artifact`, deduplicates by `(OS, Arch)`, and emits a
GHA `include:` array carrying the build-relevant fields (`name`, `os`,
`driver_lib`, `driver_artifact`, `cache_key`, plus optional `cargo_extra`,
`cargo_target`, `msvc_arch`, `vcpkg_triplet`). Used by
`build_odbc_driver` in `test-odbc.yml`. `validate_mappings` enforces every
built lane in `ODBC_PLATFORM` declares `cache_key`.

## Row schema

The complete list of keys per row, including which are required and on which
driver, is documented next to the row builders in `generate_matrix.py`
(`_build_gha_row`, `_build_core_row`). Highlights:

- `name`, `os` (GHA runner label, not raw OS), `trigger_level` — present on
  every row.
- `cloud_provider`, `py`, `hatch_env`, `driver_*`, `wheel_artifact` — odbc
  and/or python only; absent on core.
- `cargo_flags`, `cargo_target`, `coverage`, `cache_key`, `msvc_arch` — core
  only.
- `result_format` — set to `"json"` only on cells from `JSON_CELLS`.
