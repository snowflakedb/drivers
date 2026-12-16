# coregen

Generates the gosnowflake core modules from `sf_core` libraries. The same
command produces the release content for S3 and the proxy directory the proof
of concept tests against.

## Usage

```bash
go run . -version <version> -driver-src <gosnowflake dir> [-license <file>] \
  (-out <proxy dir> | -dirs <dir>) \
  -dynamic <os>-<arch>=<shared library> ... \
  -static <os>-<arch>=<libsf_core.a> -static-ldflags '<os>-<arch>=<flags>' ...
```

| Flag | Meaning |
|------|---------|
| `-version` | A semantic version such as `v1.2.3`, or `devel`. |
| `-driver-src` | The driver module's source directory, `gosnowflake`. |
| `-license` | A file copied into every core module and the driver release as `LICENSE`. |
| `-out` | Writes GOPROXY files: `<module>/@v/list`, `<version>.info`, `<version>.mod` and `<version>.zip`. Existing versions in the directory stay. |
| `-dirs` | Also writes each module as an unzipped directory. |
| `-dynamic` | One shared library per platform. Repeatable. |
| `-static`, `-static-ldflags` | One static archive per platform, and the native libraries it links against. Repeatable. |

## What it generates

For a release version, under `go.snowflake.com/drivers/gosnowflake`:

| Module | Contents |
|--------|----------|
| `core/<os>-<arch>` | the shared library, gzip-compressed and embedded with `go:embed`; an `init` that registers it with its SHA-256 |
| `core/<os>-<arch>-static` | `libsf_core.a` and a cgo file with its `#cgo LDFLAGS`; a `!cgo` file that fails the build with `undefined: staticCoreRequiresCGOEnabled` |
| `core/all` | one blank import per dynamic platform, each in a file with that platform's `_<os>_<arch>` suffix |
| the driver | a copy of `-driver-src` whose `go.mod` requires every core module at the same version |

Every core module requires the driver at its own version, and its `lock.go`
refers to `coreabi.Driver<version>`, for example `coreabi.DriverV1_2_3`. In the
driver copy, coregen renames `DriverDevel` in `internal/coreabi/lock.go` to that
name, so a core only compiles against the driver release it was generated with.

With `-version devel`, coregen writes only `-dirs`. The devel modules require
neither the driver nor each other, so a `go.work` can combine one with the
driver source tree.

## Inputs

- **Shared libraries:** `cargo build -p sf_core --release` writes
  `libsf_core.so`, `libsf_core.dylib` or `sf_core.dll`. Embedded files are
  always named `libsf_core.<ext>.gz`.
- **Static archives:** build the staticlib and capture the native libraries
  rustc reports:

  ```bash
  cargo rustc --locked -p sf_core --release --lib --crate-type staticlib \
    -- --print native-static-libs
  ```

  Pass the printed `native-static-libs:` list as `-static-ldflags`.
- **LLVM bitcode in static archives:** since Go 1.26, the go command refuses to
  link an archive in `#cgo LDFLAGS` that contains LTO sections. Rust's
  precompiled `compiler_builtins` objects carry them, so they are removed
  before the archive goes to coregen, with `llvm-objcopy` from
  `rustup component add llvm-tools`:

  ```bash
  # macOS
  llvm-objcopy --remove-section=__LLVM,__bitcode --remove-section=__LLVM,__cmdline in.a out.a
  # Linux
  llvm-objcopy --remove-section=.llvmbc --remove-section=.llvmcmd in.a out.a
  ```

## Golden modules

[`testdata/golden`](testdata/golden) holds a release, `v1.2.3`, generated from
placeholder libraries: the six dynamic platforms, the four Linux and macOS
static ones, `core/all`, and the driver's `go.mod`. Only text is kept: the Go
files and `go.mod` of each module, plus a `MANIFEST` listing every file the
module contains, including the compressed library, the static archive and
`LICENSE`, which are not checked in. The text matches real release content
except for the library hashes and the native link flags, so a change to the
generator shows up as a diff here. The driver source is the minimal stand-in in
[`testdata/driver`](testdata/driver), so dependency changes in the real driver
do not touch the golden files.

`TestGolden` in [`golden_test.go`](golden_test.go) generates it through the same
`run` function as the command. CI runs it and fails when the files no longer
match. It also checks the libraries that are not kept: each compressed library
decompresses to its placeholder, and the Go file registers it under the
placeholder's SHA-256, which the loader verifies.

```bash
./update-golden.sh           # rewrite testdata/golden
./update-golden.sh --check   # compare only
```
