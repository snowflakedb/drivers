# gosnowflake distribution tools

The driver module, `go.snowflake.com/drivers/gosnowflake`, carries no
`sf_core`. Each platform's core ships in its own Go module,
`go.snowflake.com/drivers/gosnowflake/core/<os>-<arch>[-static]`, plus
`core/all`. The modules are generated at release time and served from S3. The
git repository never has a module at a core path, so the go command can't find
a second copy through git. The tools here produce those modules and check that
an application can use them.

| Directory | What it is |
|-----------|------------|
| [`coregen`](coregen/README.md) | The release generator: turns `sf_core` libraries into core modules and a matching driver release, as GOPROXY files or as plain directories. |
| [`poc`](poc/README.md) | The end-to-end check: customer-style applications and `run.sh`, which builds and runs them against a generated proxy directory. |

## How the pieces fit

```
sf_core (cargo)  ->  coregen  ->  proxy directory  ->  go command  ->  application
 .so/.dylib/.dll                   (S3 after release)   GOPROXY=file://  poc/testdata/apps
 libsf_core.a
```

1. Cargo builds `sf_core` for each platform.
2. coregen writes every core module, and a driver release whose `go.mod`
   requires them, into a directory laid out like a module proxy.
3. That directory is what S3 will serve. Locally and in CI, `GOPROXY=file://…`
   points the go command at it.
4. An application requires the driver and a core module and builds normally.

## Running the whole stack locally

You need the Rust toolchain from the repository's `rust-toolchain.toml`, and
Go 1.26 first on `PATH` (`run.sh` sets `GOTOOLCHAIN=local`).

```bash
gosnowflake/tools/poc/build-local.sh              # shared and static core
gosnowflake/tools/poc/build-local.sh --no-static  # shared core only
```

[`poc/build-local.sh`](poc/build-local.sh) builds `sf_core` for the current
platform only, generates the `v0.1.0-poc` and `v0.2.0-poc` releases (both are
needed for the version-alignment scenario) and a devel core, and runs
`run.sh`. Everything goes under `target/gosnowflake-poc`, which git ignores:
core libraries are never committed. The steps are
[`poc/build-core.sh`](poc/build-core.sh), which builds the libraries (the
static build recompiles `sf_core` and strips the LLVM bitcode described in
[coregen inputs](coregen/README.md#inputs)), and
[`poc/generate-modules.sh`](poc/generate-modules.sh), which runs coregen. CI
runs the same two scripts.
To use the generated proxy directory the way a customer would, without
`run.sh`, see [poc](poc/README.md#trying-it-by-hand).

## CI

| Workflow | Runs |
|----------|------|
| `.github/workflows/test-gosnowflake.yml` | The driver's tests, and coregen's tests, including the check that the [golden modules](coregen/README.md#golden-modules) match the generator. |
| `.github/workflows/test-gosnowflake-distribution-poc.yml` | The steps above on six platforms: builds `sf_core` on each runner (shared everywhere, static on Linux and macOS), generates one proxy directory, runs `run.sh` on every platform, and runs each platform's `core/all` binary cross-built on another runner. Static Windows cores are not built yet: cgo on Windows needs a MinGW build of `sf_core`. `sf_core.dll` does not export `sf_core_get_version` or `sf_core_free_string`, which `sf_core` compiles only on Unix, so on Windows `run.sh` expects loading to fail with exactly that lookup error, and fails if loading succeeds. It runs only for changes to the loader, `core.go`, the driver's `go.mod`/`go.sum` and these tools. |

Linux cores are built against the glibc of the CI runner image, a current
Ubuntu, and every scenario also runs on a current Ubuntu. The oldest glibc a
customer can load them on is therefore not established, and musl (Alpine) is
not covered. `CGO_ENABLED=0` does not change that: the embedded library still
needs its own runtime dependencies.

Linux cores are built against the glibc of the CI runner image, a current
Ubuntu, and every scenario also runs on a current Ubuntu. The oldest glibc a
customer can load them on is therefore not established, and musl (Alpine) is
not covered. `CGO_ENABLED=0` does not change that: the embedded library still
needs its own runtime dependencies.

## Changing things

- **A template or the module layout in coregen:** regenerate the golden
  modules with `coregen/update-golden.sh` and commit the result with the change.
- **The driver's `go.mod` requirements:** nothing to regenerate. The golden
  test uses `coregen/testdata/driver` as the driver source; update that copy
  only when the generated `go.mod` files should show the change.
- **A new platform:** add it to `goldenPlatforms` (and `goldenStatic` for a
  static core) in `coregen/golden_test.go`, to the matrices in the distribution
  workflow, and add `dynamic-<os>-<arch>` (and `static-<os>-<arch>`) apps under
  `poc/testdata/apps`.
