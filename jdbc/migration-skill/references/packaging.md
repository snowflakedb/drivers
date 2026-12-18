# Packaging: from `snowflake-jdbc` to `snowflake-jdbc-native`

## Artifacts

| 4.x | 5.x |
| --- | --- |
| `net.snowflake:snowflake-jdbc` (one shaded jar) | `net.snowflake:snowflake-jdbc-native` plus one OS classifier jar, or `net.snowflake:snowflake-jdbc-native-all` |
| `net.snowflake:snowflake-jdbc-fips` | `net.snowflake:snowflake-jdbc-native-fips` plus one OS classifier jar, or `net.snowflake:snowflake-jdbc-native-all-fips` |

The 5.x driver is a thin Java layer over a native library:

- `snowflake-jdbc-native` holds the Java classes. It declares its runtime dependencies (SLF4J,
  Jackson, Protobuf) in its POM, so no shading is involved.
- One classifier jar per platform holds the native library. Published classifiers:
  `linux-aarch_64`, `linux-x86_64`, `osx-aarch_64`, `osx-x86_64`, `windows-x86_64`. The driver fails
  to start when the classifier jar for the running platform is missing.
- `snowflake-jdbc-native-all` is a single jar with the classes and every platform's native library
  (about 100 MB). Use it when the build cannot pick a classifier, for example when one artifact is
  deployed to several operating systems.

Current version: `5.0.0`. The JDBC URL format (`jdbc:snowflake://...`) and the `java.sql.Driver`
registration are unchanged. The Java baseline is Java 8.

## Maven

Smallest change, one jar for every platform:

```xml
<dependency>
  <groupId>net.snowflake</groupId>
  <artifactId>snowflake-jdbc-native-all</artifactId>
  <version>5.0.0</version>
</dependency>
```

Thin jars with the platform picked by the build, using the `os-maven-plugin` extension:

```xml
<build>
  <extensions>
    <extension>
      <groupId>kr.motd.maven</groupId>
      <artifactId>os-maven-plugin</artifactId>
      <version>1.7.1</version>
    </extension>
  </extensions>
</build>

<dependencies>
  <dependency>
    <groupId>net.snowflake</groupId>
    <artifactId>snowflake-jdbc-native</artifactId>
    <version>5.0.0</version>
  </dependency>
  <dependency>
    <groupId>net.snowflake</groupId>
    <artifactId>snowflake-jdbc-native</artifactId>
    <version>5.0.0</version>
    <classifier>${os.detected.classifier}</classifier>
    <scope>runtime</scope>
  </dependency>
</dependencies>
```

A hard-coded classifier (for example `linux-x86_64`) works too when the deployment platform is
fixed.

## Gradle

```groovy
dependencies {
    implementation 'net.snowflake:snowflake-jdbc-native-all:5.0.0'
}
```

Thin jars with the platform picked by the build, using the `com.google.osdetector` plugin:

```groovy
plugins {
    id 'java'
    id 'com.google.osdetector' version '1.7.3'
}

dependencies {
    implementation 'net.snowflake:snowflake-jdbc-native:5.0.0'
    runtimeOnly "net.snowflake:snowflake-jdbc-native:5.0.0:${osdetector.classifier}"
}
```

## Checks

- Remove every `net.snowflake:snowflake-jdbc` and `snowflake-jdbc-fips` dependency, including ones
  pulled in by a BOM, a parent POM, an exclusion list or a shaded or fat-jar configuration.
- Confirm the resolved runtime classpath contains exactly one Snowflake driver, and contains a
  native classifier jar (or the `-all` jar). Maven: `mvn dependency:build-classpath`. Gradle:
  `gradle dependencies --configuration runtimeClasspath`.
- Fat-jar builds (shade, assembly, Spring Boot repackage) must keep the native library jar on the
  classpath as an ordinary jar; do not relocate or strip its resources.
