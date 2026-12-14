# Contributing

Thanks for your interest in contributing to drivers!

> This repository is a public mirror. Changes are reviewed here, then imported
> into the maintainers' internal repository, validated against the canonical CI,
> and merged — after which the merged change is mirrored back to this repo, 
> where commits are rewritten but retain the original author attribution via the Authored-by field 
> so your contributions remain visible in the public commit history.

## How to contribute

1. **Fork** this repository and create a branch for your change.
2. **Make your change**, following the conventions of the code you're editing
   (see [Running tests](#running-tests) below and the per-language directories
   for build and test setup).
3. **Run the tests** before opening a PR — see [Running CI](#running-ci) below.
4. **Open a pull request** against this repository. Keep it focused, and
   describe what changed and why.

## Running CI

You can validate your change two ways:

- **Locally** — see [Running tests](#running-tests) below for building the
  components and setting up credentials.
- **In your fork's GitHub Actions**, against your own Snowflake account — the
  full per-PR test suite runs on your own infrastructure so you get the full
  signal before opening a PR. See
  **[Running CI in your fork](docs/running-ci-in-your-fork.md)**.

## Review and merge

A maintainer reviews your pull request. Once it looks good, they import it into
the internal repository (via an `ok-to-import` label) so it runs against the
canonical internal CI before merge. When merged, the change is mirrored back to
this repository and your original PR is closed with a link to the merged commit.

## Running tests

This project contains multiple test suites across different driver implementations. Before running any tests, you'll need to set up common credentials and build the required components.

### Prerequisites

> **_NOTE:_** For snowflake cloud workspace users: the dependencies are managed by nix-shell and direnv

#### 1. Decode Secrets

All integration tests require access to Snowflake credentials. To set up the required `parameters.json` file:

```bash
# Install 1Password CLI if not already installed
# Then decode the encrypted parameters file:
./scripts/decode_secrets.sh
```

This will create a `parameters.json` file in the project root containing test credentials.

#### Environment: `PARAMETER_PATH`

Some test suites read credentials from `parameters.json` via the `PARAMETER_PATH` environment variable.

```bash
export PARAMETER_PATH="$(pwd)/parameters.json"
```

**Alternative:** If you don't have 1Password CLI installed you can provide encryption password via environment variable:
```bash
PARAMETERS_SECRET=<encryption-password> ./scripts/decode_secrets.sh 
```

**Alternative:** If you want provide different credentials that the standard ones, you can provide parameters.json yourself:

```json
{
  "testconnection": {
    "SNOWFLAKE_TEST_ACCOUNT": "your-account",
    "SNOWFLAKE_TEST_USER": "your-username",
    "SNOWFLAKE_TEST_PASSWORD": "your-password",
    "SNOWFLAKE_TEST_DATABASE": "your-database",
    "SNOWFLAKE_TEST_SCHEMA": "your-schema",
    "SNOWFLAKE_TEST_WAREHOUSE": "your-warehouse",
    "SNOWFLAKE_TEST_HOST": "your-host.snowflakecomputing.com",
    "SNOWFLAKE_TEST_ROLE": "your-role"
  }
}
```

#### 2. Build Core Components

The tests require the Rust core library to be built:

```bash
# Build all Rust components
cargo build

# Or build specific packages
cargo build --package sf_core
cargo build --package jdbc_bridge
```

#### 3. Java (required for Wiremock-based tests)

Some integration tests use the Wiremock standalone JAR (started via `java -jar ...`) to mock Snowflake endpoints.
To run those tests, make sure **Java is installed and `java` is available on your PATH**:

```bash
java -version
```

On macOS with Homebrew:

```bash
brew install --cask temurin
```

### Driver-Specific Testing

Each driver implementation has its own testing setup and requirements. See the individual README files for detailed instructions:

- **Python (PEP 249)**: See [python/README.md](python/README.md)
- **Rust Core**: See [sf_core/README.md](sf_core/README.md)
- **ODBC**: See [odbc/README.md](odbc/README.md)
- **JDBC**: See [jdbc/README.md](jdbc/README.md)

### Test Validation

The project includes a test format validator that ensures Gherkin feature files have corresponding implementations:

```bash
# Run validator
./tests/tests_format_validator/run_validator.sh

# Or run directly
cd tests/tests_format_validator/
cargo run
```

### CI/Local Environment Differences

- **Local**: Tests auto-build missing Rust components
- **CI**: Requires pre-built components and explicit environment variables
- **Docker**: Reference tests use containerized official drivers

### Troubleshooting the test setup

Problems getting the test suites to build and run:

1. **Missing parameters.json**: Run `./scripts/decode_secrets.sh` or create manually
2. **Missing Rust library**: Run `cargo build --package sf_core`

## Changelog

See the [changelog workflow](docs/changelog-workflow.md) for adding release notes,
cutting a release, rendering `CHANGELOG.md`, and running validation.
