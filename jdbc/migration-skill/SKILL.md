---
name: migrate-jdbc-to-ud
description: >
  Migrates a Java app from Snowflake JDBC 4.x (snowflake-jdbc) to the 5.x Universal Driver
  (snowflake-jdbc-native). Use for upgrading to Snowflake JDBC 5 or fixing compile errors after the bump.
---

# Migrate an application from Snowflake JDBC 4.x to the 5.x Universal Driver

Follow these steps in order. Keep every change inside the project being migrated.

## 1. Inspect the project

- Find the build files (`pom.xml`, `build.gradle`, `build.gradle.kts`) and the driver dependency:
  `net.snowflake:snowflake-jdbc` (or `snowflake-jdbc-fips`) at a 4.x version.
- Find the code that touches the driver: `grep -rn "net.snowflake.client" src` and every connection
  URL, `Properties` object and configuration file that sets Snowflake connection parameters.
- Run the project's build and tests once before changing anything, so later failures can be
  attributed to the migration.

## 2. Swap the artifact

The 5.x driver ships under different artifact IDs, and the native library comes as a separate jar.
Read [references/packaging.md](references/packaging.md) and apply it to the build tool in use.
Do not keep both the 4.x and the 5.x driver on the classpath.

## 3. Fix compile errors

Compile the project. Fix every error against the 5.x API using
[references/removed-api.md](references/removed-api.md):

- Replace a removed or renamed call with its documented equivalent.
- When the guide says there is no equivalent, remove that feature from the code and keep the rest
  of the application working. Never leave a stub that silently does nothing; record the removal in
  the report.
- Never import a class from a `net.snowflake.client.internal` package. Those packages are not API
  and their layout differs between 4.x and 5.x.

## 4. Review configuration and behavior

Compiling is not enough: several differences only change runtime behavior or connection
parameters. Read [references/behavior-differences.md](references/behavior-differences.md). For
every difference that applies to this project:

- Search the code and configuration for the parameter, API or behavior the entry names, for example
  connection URL parameters, `Properties` keys, DataSource setters and error handling.
- Apply the change the entry describes. Where the entry says a value's meaning changed, convert the
  value so the application keeps its intent.
- Skip entries that do not apply, and do not report them.

## 5. Build and test

Run the project's build and its tests. Fix failures that come from the migration. Do not edit or
delete a test only to make it pass; if a test asserts 4.x behavior that the guide documents as
changed, update the expectation and say so in the report.

## 6. Write the migration report

Create `MIGRATION_REPORT.md` in the project root. For every change you made that touches a
documented difference, write one section containing:

- the ID of the difference (for example `easy-logging-not-supported`), when the reference has one,
- what it did on 4.x,
- what happens on 5.x,
- what you changed.

List separately anything you removed because 5.x has no equivalent, and anything you could not
verify without a Snowflake connection.
