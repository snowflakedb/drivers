# Migration skills

Agent skills that move an application from an old Snowflake driver to the Universal Driver release of
the same driver:

| Driver | From | To |
|---|---|---|
| Python | `snowflake-connector-python` 3.x / 4.x | 5.x |
| JDBC | `net.snowflake:snowflake-jdbc` 3.x / 4.x | `net.snowflake:snowflake-jdbc-native` 5.x |
| Node.js | `snowflake-sdk` 2.x / 3.x | 4.x |
| ODBC | Snowflake ODBC 3.x | 4.x |
| .NET, Go | best effort | |

`snowflake-universal-driver-migration/` is a single skill for every driver. When it runs, it detects how
the project is built and tested and asks you to confirm or correct that. It downloads the behavior-difference
catalog of the release it migrates to from this repository (`*/behavior_differences/`,
`nodejs/BehaviorDifferences.yaml`), along with the official migration guides, scans the project and writes
`MIGRATION_REPORT.md` with the findings grouped by kind (dependencies, removed API, errors, result values,
config, logging, old-driver bugs). Up to this point nothing from your project is installed or run.

You then choose to stop with the report or to let it edit. In edit mode it asks which groups to apply, runs
your tests on the old driver, applies the approved fixes, switches the dependency, and reruns the tests until
the results match. Differences that only show up when compiling or testing are added to the report, and a
new kind of change is asked about before it is fixed.

## Use

Copy the skill directory to wherever your agent loads skills from. For Claude Code that is
`.claude/skills/` in your project or `~/.claude/skills/`. Then ask the agent to migrate the project:

```text
Migrate this project to the Snowflake Universal Driver using the snowflake-universal-driver-migration skill.
```

You can also point the agent at `SKILL.md` directly: `Read <path>/SKILL.md and follow it.`

Requirements:
- Python 3.8 or later, standard library only, on Linux, macOS or Windows. No bash needed.
- Network access to GitHub, the package registry for your driver, and docs.snowflake.com.
- The project's own build and test tools.

In edit mode the agent runs your tests (and the app, if you give it a run command) twice, once on the old
driver and once on the new one. If they connect to Snowflake, give it the credentials they normally use.

By default the skill keeps the old observable behavior where the old driver was arguably wrong, and
reports each such case as a decision for you. In the report, a finding of this kind includes the option
to adopt the new behavior instead.
