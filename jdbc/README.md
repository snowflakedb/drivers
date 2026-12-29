# Snowflake JDBC Driver

This is a JDBC driver for Snowflake. It provides the JDBC interface in Java and delegates to the shared native Rust core (`sf_core`) via JNI (`jdbc_bridge`).

See [CHANGELOG.md](CHANGELOG.md) for release notes and [behavior_differences/](behavior_differences/) for documented differences from the previous `snowflake-jdbc` driver.

## Consuming the driver

The driver is published under `net.snowflake` in three flavors:

| Coordinate | What it is |
|---|---|
| `net.snowflake:snowflake-jdbc-native:<version>:<classifier>` | **Recommended.** Self-contained *per-platform* jar: thin Java + that platform's native, in one artifact. Dependencies (protobuf, Jackson, …) resolve from the POM. One dependency, one platform. |
| `net.snowflake:snowflake-jdbc-native-all` | Self-contained *fat* jar: all dependencies shaded **and** every platform's native bundled in. Portable across platforms in a single artifact; larger, and shades transitive deps. |
| `net.snowflake:snowflake-jdbc-native` (no classifier) | **Advanced / native-free.** No native bundled — the JVM resolves the lib from `CORE_PATH` or the `jdbc.library.path` system property. Used on unlisted platforms or when you supply the native out-of-band. Not runnable on its own. |
| `net.snowflake:snowflake-jdbc-native-fips:<version>:<classifier>` | FIPS *per-platform* jar: same Java as the standard classifier jar, with a `jdbc_bridge` built against the AWS-LC FIPS module. |
| `net.snowflake:snowflake-jdbc-native-all-fips` | FIPS *fat* jar: same Java as `-all`, with only FIPS natives. Do not mix this with the standard `-all` jar. |

The `<classifier>` follows the [`os-maven-plugin`](https://github.com/trustin/os-maven-plugin) / [`osdetector`](https://github.com/google/osdetector-gradle-plugin) convention: `linux-x86_64`, `linux-aarch_64`, `osx-x86_64`, `osx-aarch_64`, `windows-x86_64`, `windows-aarch_64`.

> **Note on the classifier-less coordinate.** A bare `net.snowflake:snowflake-jdbc-native:<version>`
> (no classifier) *resolves* fine but is native-free, so it fails at first use with a signpost
> pointing back here. Maven and Gradle cannot auto-substitute the platform classifier from
> module metadata alone, so pick a classifier explicitly (below) or use `-all`.

### Per-platform classifier jar — Maven (recommended)

Add the `os-maven-plugin` extension so `${os.detected.classifier}` fills in automatically:

```xml
<build><extensions>
  <extension>
    <groupId>kr.motd.maven</groupId><artifactId>os-maven-plugin</artifactId><version>1.7.1</version>
  </extension>
</extensions></build>

<dependencies>
  <dependency>
    <groupId>net.snowflake</groupId><artifactId>snowflake-jdbc-native</artifactId>
    <version>5.0.0</version><classifier>${os.detected.classifier}</classifier>
  </dependency>
</dependencies>
```

(Or hard-code the classifier, e.g. `<classifier>osx-aarch_64</classifier>`, when you build for a fixed target.)

### Per-platform classifier jar — Gradle (recommended)

Apply the `osdetector` plugin so `osdetector.classifier` fills in the running platform:

```groovy
plugins { id 'com.google.osdetector' version '1.7.3' }

dependencies {
    implementation "net.snowflake:snowflake-jdbc-native:5.0.0:${osdetector.classifier}"
}
```

(Or hard-code the classifier, e.g. `...:5.0.0:osx-aarch_64`, when you build for a fixed target.)

### Self-contained fat jar (portable, all platforms in one)

```groovy
implementation 'net.snowflake:snowflake-jdbc-native-all:5.0.0'
```

Protobuf and Jackson are relocated under `net.snowflake.client.jdbc.internal`. The fat jar does not bundle SLF4J; the default logger is JUL. Selecting `net.snowflake.client.log.SLF4JLogger` requires the application to provide `slf4j-api`.

### FIPS jars

The FIPS coordinates use the same classifiers as the standard jars except `windows-aarch_64` (`linux-x86_64`, `linux-aarch_64`, `osx-x86_64`, `osx-aarch_64`, `windows-x86_64`). Change only the `artifactId`. Linux FIPS natives are glibc only; there is no musl FIPS native and no Windows ARM64 FIPS native.

```xml
<dependency>
  <groupId>net.snowflake</groupId><artifactId>snowflake-jdbc-native-fips</artifactId>
  <version>5.0.0</version><classifier>${os.detected.classifier}</classifier>
</dependency>
```

```groovy
implementation "net.snowflake:snowflake-jdbc-native-fips:5.0.0:${osdetector.classifier}"
// or the portable fat jar:
implementation 'net.snowflake:snowflake-jdbc-native-all-fips:5.0.0'
```

Call `getFipsStatus()` once at process start, before opening a connection. A true value means this process loaded the FIPS build and its TLS provider is in FIPS mode. It does not certify the rest of the deployment.

```java
if (!new SnowflakeDriver().getFipsStatus().isFips()) {
  throw new IllegalStateException("Snowflake driver is not the FIPS build");
}
```

The old `snowflake-jdbc-fips` jar installed BouncyCastle FIPS as a JVM provider. These jars do not. Crypto is in the native library. `verify_certificates=false` and `tls_skip_verify=true`, which the standard jars accept, are rejected. 3DES-encrypted and traditional MD5-encrypted PEM keys are rejected.

## Testing

- Set up credentials (see main [README.md](../README.md) for setup instructions)
- Java 8+
- Gradle (use the bundled `./gradlew` wrapper)

### Running Tests

```bash
export CORE_PATH="$(pwd)/target/debug/libsf_core.dylib"
export PARAMETER_PATH="$(pwd)/parameters.json"
cd jdbc/

# Build and run all tests
./gradlew test

# Run with verbose output
./gradlew test --info

# Run specific test class
./gradlew test --tests SnowflakeDriverTest

# Generate old-driver reference coverage (JaCoCo XML + HTML)
./gradlew referenceTest

# Clean and rebuild
./gradlew clean build test
```

### Coverage Streams In CI

- CI runs old-driver reference coverage from `build/reports/jacoco/referenceTest/coverage.xml`.
- CI prints overall line coverage in logs and `GITHUB_STEP_SUMMARY` via `jdbc/ci/reference_tests/extract_coverage.py`.
- JaCoCo artifacts are uploaded as workflow artifacts for inspection.

### Local Coverage Extraction

```bash
python3 ci/reference_tests/extract_coverage.py \
  --report build/reports/jacoco/referenceTest/coverage.xml \
  --label "OLD JDBC reference"
```

### Requirements

- Java 8+
- Gradle (use the bundled `./gradlew` wrapper)
- Built Rust components: `sf_core` and `jdbc_bridge`
- Parameters: `parameters.json` (see main [README.md](../README.md) for setup instructions)

### Lombok

`jdbc` uses Lombok in production and test sources via Gradle annotation processors.

If your IDE shows unresolved Lombok symbols, enable annotation processing for the project and refresh Gradle.
