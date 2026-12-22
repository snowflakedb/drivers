# Sources (when the script cannot fetch them)

Public repo `github.com/snowflakedb/drivers`. Release tags `<prefix>/<version>`; prefer the tag of the
version you install (`main` can describe unreleased behavior). List files:
`gh api repos/snowflakedb/drivers/git/trees/<tag>?recursive=1` (or `.../contents/<dir>?ref=<tag>`);
raw file: `https://raw.githubusercontent.com/snowflakedb/drivers/<tag>/<path>`.
A local clone works offline: `ud_migrate.py all . --bd-source <checkout>`.

| Driver | Tag prefix | BD catalog path | New changelog | Migration guide (docs.snowflake.com/en/...) |
|---|---|---|---|---|
| Python | `snowflake-connector-python/` | `python/behavior_differences/**.yaml` | `python/CHANGELOG.md` | `developer-guide/python-connector/python-connector-upgrade` |
| JDBC | `snowflake-jdbc/` | `jdbc/behavior_differences/**.yaml` | `jdbc/CHANGELOG.md` | `developer-guide/jdbc/jdbc-migrate-5x` (3.x first: `developer-guide/jdbc/jdbc-migration`) |
| Node.js | `snowflake-connector-nodejs/` | `nodejs/BehaviorDifferences.yaml` (one file, numbered) | `nodejs/CHANGELOG.md` | `release-notes/clients-drivers/nodejs-2026` |
| ODBC | `snowflake-odbc/` | `odbc_tests/behavior_differences/**.yaml` | `odbc/CHANGELOG.md` | `developer-guide/odbc/odbc-migration` |
| .NET | (none yet) | `dotnet/behavior_differences/**.yaml` | `dotnet/CHANGELOG.md` | - |
| Go | - | - | - | - |

BD yaml fields: `status` (`allowed` shipped difference, `todo` real but may change, `fixed` the team changed
the new driver - "same as the old driver" means no difference, other text may still differ from your old
driver, `unknown` unreviewed), `is_breaking_change`, `impact` (high/medium/low), `type`
(`api_incompatibility`, `bugfix`, `bug`, `enhancement`), `old_driver_behavior`, `new_driver_behavior`,
`description`.

Also: `docs/troubleshooting/wrappers/<driver>.md`; release notes
`docs.snowflake.com/en/release-notes/clients-drivers/<python-connector|jdbc|odbc|nodejs>-<year>`;
registries: PyPI `pypi.org/pypi/snowflake-connector-python/json`, npm `registry.npmjs.org/snowflake-sdk`,
Maven `repo1.maven.org/maven2/net/snowflake/snowflake-jdbc-native/`, ODBC
`sfc-repo.snowflakecomputing.com/odbc/<linux|linuxaarch64|mac64|macaarch64|win64>/<version>/`.
If nothing works, ask the user for the list, or proceed from the guide and say so in the report.
