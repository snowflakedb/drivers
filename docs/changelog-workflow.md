# Changelog workflow

Each driver component keeps in-progress release notes as separate files under
`<component>/changelog/unreleased/`. This avoids conflicts between pull
requests that would otherwise edit the same `CHANGELOG.md` lines.

## Add a release note

Classify the pull request before adding a fragment:

- User-facing changes use `breaking`, `feature`, `change`, or `bugfix`.
- Dependency updates use `dependency`.
- Driver implementation changes that customers cannot observe use `internal`.
- Tests, CI, documentation, and AI configuration do not need a fragment.
- JDBC uses these same categories. A user-facing or internal JDBC change gets a fragment under `jdbc/changelog/unreleased/`.
- ODBC does not record `internal` notes. Do not add a fragment with `category: internal` under `odbc/changelog/`, and leave an ODBC-only internal change out of the PR `## Changelog` section. The validator rejects `internal` in `unreleased/` and in version folders newer than `v4.3.0`. Keep `category: breaking` for a breaking change; for versions newer than `v4.3.0` the renderer lists it first under `Changes:`, not `Breaking changes:`. `.claude/rules/odbc-changelog.md` states these overrides.

Create `<component>/changelog/unreleased/<slug>.md`. The slug uses lowercase
words separated by hyphens and does not start with a number. The category
lives in the fragment metadata:

```markdown
---
category: bugfix
---

- Fixed connection reset on idle timeout. (snowflakedb/drivers#42)
```

Start the bullet with `Added`, `Fixed`, `Removed`, `Improved`, `Changed`, or
`Bumped`. Every user-facing or internal bullet ends with the pull request link
in the form `(snowflakedb/drivers#N)`. Put the same bullet in the pull
request's final `## Changelog` section.

Do not add a bullet directly to `CHANGELOG.md`. Its `Upcoming Release` section
only points readers to `changelog/unreleased/`.

Validate the result locally. The pre-commit hook runs the same command:

```bash
python3 scripts/check_changelog.py --base origin/main
```

For fragments the change adds or modifies, every bullet has to end with its
link. Locally, a missing link or `(snowflakedb/drivers#TBD)` is a warning,
so a fragment can be committed before the pull request exists. CI rejects
both, and on a pull request it also rejects an added fragment that cites a
different pull request number. A bullet that does not start with a past-tense
verb is only a warning.

Unless a pull request label allows it (see "Override the release checks"
below), the comparison also rejects edits to released sections and released
version folders. It also rejects `internal-improvements`,
`test-improvements`, and `known-issues` under `changelog/unreleased/`. Those categories are valid only
in a version folder that already shipped them. CI passes the pull request's
base commit instead of `origin/main`.

## Cite a .NET behavior difference

A .NET behavior difference that ships as is has `status: allowed` in
`dotnet/behavior_differences/<area>/<slug>.yaml`. Every such entry is listed
by at least one .NET fragment, so the difference reaches customers in the
release notes. The pull request that sets `allowed` adds the fragment unless
one already lists the entry:

```markdown
---
category: breaking
behavior_differences: [BD#select-rows-affected-reports-row-count]
---

- Changed `ExecuteNonQuery` and `RecordsAffected` to return the row count of a SELECT instead of -1. (snowflakedb/drivers#42)
```

The bullet describes the difference in public API terms, without the
registry's internal `rationale`. One fragment may list several entries, and
an entry may appear in more than one fragment.

`check_changelog.py` fails when a `dotnet/behavior_differences/` entry has
`status: allowed` and no fragment under `dotnet/changelog/unreleased/` or a
.NET version folder lists it, and when a fragment lists an id with no
registry entry. Any fragment that lists the entry counts, including one an
earlier pull request added; the check does not require the fragment to be
new in the pull request that sets `allowed`. Other components do not accept
`behavior_differences:` yet.

## Cut a release

For a release such as ODBC `v4.2.0`:

1. Create `odbc/changelog/v4.2.0/`.
2. Move the fragments included in the release from
   `odbc/changelog/unreleased/` into that directory without changing their
   contents:

   ```bash
   mkdir odbc/changelog/v4.2.0
   git mv odbc/changelog/unreleased/*.md odbc/changelog/v4.2.0/
   ```

   Move individual files instead when some notes belong to a later release.

   A new release folder may also hold fragments added directly, for example `sf_core` notes that the driver ships. The checker accepts added files there and rejects edited or renamed ones.

3. Add `odbc/changelog/v4.2.0/.release` when the release has a date or leaves
   fragments under `unreleased/`. List each fragment left behind on its own
   `deferred:` line:

   ```yaml
   date: October 20, 2026
   deferred: retry-on-timeout.md
   ```

   For ODBC, validation with `--base` rejects a new release folder that leaves
   one of the base's `unreleased/` fragments in place without a `deferred:`
   line. A note that lands on `main` after the cut then fails the checks on the
   merged result instead of quietly missing the release. Fragments the same
   change adds to `unreleased/` need no line.

4. Render the new section:

   ```bash
   python3 scripts/check_changelog.py --render
   ```

5. Validate against the branch from which the release is cut:

   ```bash
   python3 scripts/check_changelog.py --base origin/main
   ```

The renderer adds `## v4.2.0` to `odbc/CHANGELOG.md`, groups bullets by
category, and omits fragment metadata. For ODBC versions newer than `v4.3.0`,
it lists `breaking` fragments under `Changes:` (before the other changes) and
omits `internal` fragments. It preserves older release sections and
leaves fragments not selected for the release under `unreleased/`.

After the release lands, both the version folder and its matching
`CHANGELOG.md` section are frozen. By default, corrections go through a new
unreleased fragment rather than rewriting shipped history.

## Override the release checks

The pull request label `changelog:edit-released-versions` relaxes the
comparison in CI. It allows adding, editing, or deleting files in version
folders and `CHANGELOG.md` sections that already exist on the base, for
example to bring a shipped section on `main` in line with its release branch.
Fragments the pull request adds to or edits in those folders still need a
`(snowflakedb/drivers#N)` link citing the pull request that made the change.
The check prints each problem the label lifts as a warning, and the rest of
the comparison still applies. Renaming a released version folder is still an
error, because the new folder accepts only added files and files moved
unchanged from `unreleased/`.

A release pull request needs no label to add notes to its new version folder:
the folder accepts added files and files moved unchanged from `unreleased/`.

Adding or removing the label re-runs `pre-commit` and `validations` on a pull
request that runs its checks on GitHub Actions: `label-dispatch.yml` cancels
the runs in flight and re-runs them, and a re-run reads the live labels. On a
pull request labelled `ci:buildkite`, adding the label does not re-run
anything, so the required `pre-commit` check stays red. Push a commit to start
a build that sees the label. Alternatively, rebuild in Buildkite and then use
"Re-run all jobs" on the pull request's Buildkite route workflow run once the
rebuild has finished. In the merge queue, the labels are read from the queued pull
request; if that lookup fails, the check runs without the override.

Locally, `CHANGELOG_ALLOW_RELEASED_EDITS=1` (or `--allow-released-edits`) has
the same effect.

When a note has to join a release that is on `main` but not yet tagged, list the
release in `scripts/changelog_freeze_ignore.txt`, one `<component>/<version>` per line,
and `#` starts a comment. A listed release accepts added fragments and
fragments moved unchanged from `unreleased/`, and its `CHANGELOG.md` section
may change. Edited, renamed, and deleted fragments are still errors. The file
is absent by default. Delete the line, and the file, when the release is tagged.

## Automation and AI guidance

- `scripts/check_changelog.py` validates and renders changelogs.
- `.github/workflows/validations.yml` runs the comparison against the pull
  request base.
- `.pre-commit-config.yaml` runs the same check against `origin/main`.
- `.github/actions/changelog-override-labels` turns the pull request labels
  into the environment variables `scripts/check_changelog.py` reads.
- `.claude/rules/changelog-format.md` and
  `.cursor/rules/changelog-format.mdc` give coding agents the same format,
  classification, and release rules.
- `.claude/rules/odbc-changelog.md` and `.cursor/rules/odbc-changelog.mdc`
  state the ODBC heading and `internal` overrides and the `deferred:` line
  rule for new ODBC release folders.
- `.ai/review/universal-driver-changelog.yaml` applies those expectations
  during pull request review.
