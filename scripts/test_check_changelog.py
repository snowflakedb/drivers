"""Unit tests for scripts/check_changelog.py: fragment parsing, behavior-difference citations, PR links, and the release overrides.

Run with:
    python3 -m unittest scripts/test_check_changelog.py -v
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import os
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "check_changelog.py"
INTERNAL_REPO = "snowflake-eng" + "/drivers"
UPCOMING = "# Changelog\n\n## Upcoming Release\n\nIn-progress notes are files under `changelog/unreleased/`.\n"


def _load():
    spec = importlib.util.spec_from_file_location("check_changelog", MODULE_PATH)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


def _fragment(*, bd_line: str | None = None, category: str = "breaking") -> str:
    header = [f"category: {category}"]
    if bd_line is not None:
        header.append(bd_line)
    return "---\n" + "\n".join(header) + f"\n---\n\n- Changed X. ({INTERNAL_REPO}#1)\n"


def _entry(status: str) -> str:
    return (
        'name: "Example"\n'
        f"status: {status}\n"
        "type: unknown\n"
        "reviewed: true\n"
        "impact: low\n"
        "is_breaking_change: false\n"
    )


class ParseFragmentTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def test_lists_behavior_differences(self) -> None:
        parsed = self.mod.parse_fragment(_fragment(bd_line="behavior_differences: [BD#a-b, BD#c]"))

        self.assertEqual(parsed.errors, [])
        self.assertEqual(parsed.category, "breaking")
        self.assertEqual(parsed.behavior_differences, ("BD#a-b", "BD#c"))

    def test_category_only_fragment_has_no_behavior_differences(self) -> None:
        parsed = self.mod.parse_fragment(_fragment())

        self.assertEqual((parsed.errors, parsed.behavior_differences), ([], ()))

    def test_rejects_malformed_lists(self) -> None:
        cases = {
            "behavior_differences: BD#a": ["behavior_differences must be a list such as [BD#some-slug]"],
            "behavior_differences: []": ["behavior_differences is empty"],
            "behavior_differences: [BD#Upper]": [
                "behavior_differences item 'BD#Upper' is not BD#<kebab-case-slug>"
            ],
            "behavior_differences: [5]": ["behavior_differences item '5' is not BD#<kebab-case-slug>"],
            "behavior_differences: [BD#a, BD#a]": ["behavior_differences lists BD#a more than once"],
        }
        for line, expected in cases.items():
            with self.subTest(line=line):
                self.assertEqual(self.mod.parse_fragment(_fragment(bd_line=line)).errors, expected)

    def test_rejects_the_field_twice(self) -> None:
        text = _fragment(bd_line="behavior_differences: [BD#a]\nbehavior_differences: [BD#b]")

        self.assertEqual(
            self.mod.parse_fragment(text).errors, ["behavior_differences is set more than once"]
        )

    def test_rejects_other_fields(self) -> None:
        self.assertEqual(
            self.mod.parse_fragment(_fragment(bd_line="owner: me")).errors,
            ["only category and behavior_differences fields are allowed in fragment metadata"],
        )


class ValidateBdCitationsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for component in ("dotnet", "python"):
            (self.root / component / "changelog" / "unreleased").mkdir(parents=True)
            (self.root / component / "CHANGELOG.md").write_text(UPCOMING, encoding="utf-8")

    def _write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def _errors(self) -> list[str]:
        return self.mod.validate(self.root)

    def test_allowed_entry_without_fragment_is_an_error(self) -> None:
        self._write("dotnet/behavior_differences/query/rows-affected.yaml", _entry("allowed"))

        self.assertEqual(
            self._errors(),
            [
                "dotnet/behavior_differences/query/rows-affected.yaml: status allowed needs a "
                "changelog fragment under dotnet/changelog/ whose behavior_differences lists "
                "BD#rows-affected"
            ],
        )

    def test_allowed_entry_cited_by_an_unreleased_fragment_passes(self) -> None:
        self._write("dotnet/behavior_differences/query/rows-affected.yaml", _entry("allowed"))
        self._write(
            "dotnet/changelog/unreleased/rows-affected.md",
            _fragment(bd_line="behavior_differences: [BD#rows-affected]"),
        )

        self.assertEqual(self._errors(), [])

    def test_allowed_entry_cited_by_a_released_fragment_passes(self) -> None:
        self._write("dotnet/behavior_differences/query/rows-affected.yaml", _entry('"allowed"'))
        self._write(
            "dotnet/changelog/v1.0.0/rows-affected.md",
            _fragment(bd_line="behavior_differences: [BD#rows-affected]"),
        )
        self._write(
            "dotnet/CHANGELOG.md",
            UPCOMING + f"\n## v1.0.0\n\nBreaking changes:\n\n- Changed X. ({INTERNAL_REPO}#1)\n",
        )

        self.assertEqual(self._errors(), [])

    def test_other_statuses_need_no_fragment(self) -> None:
        for status in ("unknown", "todo", "fixed"):
            self._write(f"dotnet/behavior_differences/query/{status}-entry.yaml", _entry(status))

        self.assertEqual(self._errors(), [])

    def test_same_slug_in_two_areas_is_an_error(self) -> None:
        self._write("dotnet/behavior_differences/connection/put-get.yaml", _entry("allowed"))
        self._write("dotnet/behavior_differences/query/put-get.yaml", _entry("todo"))
        self._write(
            "dotnet/changelog/unreleased/put-get.md",
            _fragment(bd_line="behavior_differences: [BD#put-get]"),
        )

        self.assertEqual(
            self._errors(),
            [
                "dotnet/behavior_differences/query/put-get.yaml: BD#put-get is also defined by "
                "dotnet/behavior_differences/connection/put-get.yaml; slugs are unique across areas"
            ],
        )

    def test_same_slug_in_another_component_registry_is_independent(self) -> None:
        self._write("dotnet/behavior_differences/query/put-get.yaml", _entry("allowed"))
        self._write("python/behavior_differences/query/put-get.yaml", _entry("allowed"))

        self.assertEqual(
            self._errors(),
            [
                "dotnet/behavior_differences/query/put-get.yaml: status allowed needs a "
                "changelog fragment under dotnet/changelog/ whose behavior_differences lists "
                "BD#put-get"
            ],
        )

    def test_citing_a_missing_entry_is_an_error(self) -> None:
        self._write(
            "dotnet/changelog/unreleased/rows-affected.md",
            _fragment(bd_line="behavior_differences: [BD#no-such-entry]"),
        )

        self.assertEqual(
            self._errors(),
            [
                "dotnet/changelog/unreleased/rows-affected.md: BD#no-such-entry has no entry "
                "under dotnet/behavior_differences/"
            ],
        )

    def test_citation_outside_a_registry_component_is_an_error(self) -> None:
        self._write(
            "python/changelog/unreleased/rows-affected.md",
            _fragment(bd_line="behavior_differences: [BD#rows-affected]"),
        )

        self.assertEqual(
            self._errors(),
            [
                "python/changelog/unreleased/rows-affected.md: behavior_differences is only "
                "supported in dotnet fragments"
            ],
        )

    def test_rendered_changelog_omits_the_metadata(self) -> None:
        self._write("dotnet/behavior_differences/query/rows-affected.yaml", _entry("allowed"))
        self._write(
            "dotnet/changelog/v1.0.0/rows-affected.md",
            _fragment(bd_line="behavior_differences: [BD#rows-affected]"),
        )

        self.mod.render_changelogs(self.root)

        self.assertEqual(
            (self.root / "dotnet" / "CHANGELOG.md").read_text(encoding="utf-8"),
            UPCOMING + f"\n## v1.0.0\n\nBreaking changes:\n\n- Changed X. ({INTERNAL_REPO}#1)\n",
        )


def _bugfix(*bullets: str) -> str:
    return "---\ncategory: bugfix\n---\n\n" + "".join(f"{b}\n" for b in bullets)


class CheckBulletLinksTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def _check(self, text: str, *, added: bool = True, pr_number: int | None = None, strict: bool = False):
        findings = self.mod.check_bullet_links(
            "c/changelog/unreleased/x.md", text, added=added, pr_number=pr_number, strict=strict
        )
        return findings.errors, findings.warnings

    def test_well_formed_bullet_passes_in_every_mode(self) -> None:
        text = _bugfix(f"- Fixed X. ({INTERNAL_REPO}#7)")
        for pr_number, strict in ((None, False), (None, True), (7, False)):
            with self.subTest(pr_number=pr_number, strict=strict):
                self.assertEqual(self._check(text, pr_number=pr_number, strict=strict), ([], []))

    def test_missing_link_warns_locally(self) -> None:
        self.assertEqual(
            self._check(_bugfix("- Fixed X.")),
            ([], [f"c/changelog/unreleased/x.md:5: bullet has no ({INTERNAL_REPO}#N) link at the end; CI rejects it"]),
        )

    def test_tbd_warns_locally_and_fails_when_strict(self) -> None:
        text = _bugfix(f"- Fixed X. ({INTERNAL_REPO}#TBD)")
        message = "c/changelog/unreleased/x.md:5: bullet cites #TBD instead of a pull request number"

        self.assertEqual(self._check(text), ([], [f"{message}; CI rejects it"]))
        self.assertEqual(self._check(text, strict=True), ([message], []))
        self.assertEqual(self._check(text, pr_number=3), ([message], []))

    def test_public_repository_link_is_always_an_error(self) -> None:
        self.assertEqual(
            self._check(_bugfix("- Fixed X. (snowflakedb/drivers#7)")),
            (
                [
                    "c/changelog/unreleased/x.md:5: cites snowflakedb/drivers#7; cite "
                    f"{INTERNAL_REPO}#N, the pull request number in this repository"
                ],
                [],
            ),
        )

    def test_text_after_the_link_is_an_error(self) -> None:
        self.assertEqual(
            self._check(_bugfix(f"- Fixed X ({INTERNAL_REPO}#7).")),
            ([f"c/changelog/unreleased/x.md:5: bullet must end with its ({INTERNAL_REPO}#N) link"], []),
        )

    def test_added_fragment_must_cite_this_pull_request(self) -> None:
        text = _bugfix(f"- Fixed X. ({INTERNAL_REPO}#7)")

        self.assertEqual(
            self._check(text, pr_number=8),
            ([f"c/changelog/unreleased/x.md:5: cites {INTERNAL_REPO}#7, but this pull request is #8"], []),
        )
        self.assertEqual(self._check(text, added=False, pr_number=8), ([], []))

    def test_link_on_a_wrapped_line_counts_but_not_on_a_sub_bullet(self) -> None:
        wrapped = _bugfix("- Fixed X when the session", f"  expires. ({INTERNAL_REPO}#7)")
        sub_bullet = _bugfix("- Fixed X:", f"  - in Y. ({INTERNAL_REPO}#7)")

        self.assertEqual(self._check(wrapped, strict=True), ([], []))
        self.assertEqual(
            self._check(sub_bullet, strict=True),
            ([f"c/changelog/unreleased/x.md:5: bullet has no ({INTERNAL_REPO}#N) link at the end"], []),
        )

    def test_bullet_without_a_past_tense_verb_only_warns(self) -> None:
        self.assertEqual(
            self._check(_bugfix(f"- `Execute` now retries. ({INTERNAL_REPO}#7)"), strict=True),
            (
                [],
                [
                    "c/changelog/unreleased/x.md:5: bullet starts with '`Execute`'; changelog "
                    "bullets start with a past-tense verb such as Added or Fixed"
                ],
            ),
        )
        for verb in ("Bumped", "Kept", "Built", "Rewrote"):
            with self.subTest(verb=verb):
                self.assertEqual(
                    self._check(_bugfix(f"- {verb} X. ({INTERNAL_REPO}#7)")), ([], [])
                )


class _GitRepoTestCase(unittest.TestCase):
    """A temporary git repository with a ``main`` branch, isolated from the caller's git and changelog settings."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        env = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith(("GIT_", "CHANGELOG_"))
        }
        env["GIT_CONFIG_GLOBAL"] = os.devnull
        env_patch = unittest.mock.patch.dict(os.environ, env, clear=True)
        env_patch.start()
        self.addCleanup(env_patch.stop)
        self._git("init", "-q", "-b", "main")

    def _git(self, *args: str) -> None:
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def _write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def _commit_base(self) -> None:
        self._git("add", "-A")
        self._git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "base")

    def _main(self, *args: str) -> tuple[int, str]:
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            code = self.mod.main(["--root", str(self.root), *args])
        return code, stderr.getvalue()


class ValidatePrLinksTests(_GitRepoTestCase):
    def setUp(self) -> None:
        super().setUp()
        self._write("python/changelog/unreleased/old.md", _bugfix("- Fixed old. (snowflakedb/drivers#1)"))
        self._write("python/changelog/unreleased/edited.md", _bugfix(f"- Fixed edited. ({INTERNAL_REPO}#2)"))
        self._commit_base()

    def test_checks_only_added_and_modified_fragments(self) -> None:
        self._write("python/changelog/unreleased/new.md", _bugfix(f"- Fixed new. ({INTERNAL_REPO}#5)"))
        self._write(
            "python/changelog/unreleased/edited.md",
            _bugfix(f"- Fixed edited wording. ({INTERNAL_REPO}#2)", "- Fixed more."),
        )

        findings = self.mod.validate_pr_links(self.root, "main", pr_number=6, strict=False)

        self.assertEqual(
            sorted(findings.errors),
            [
                f"python/changelog/unreleased/edited.md:6: bullet has no ({INTERNAL_REPO}#N) link at the end",
                f"python/changelog/unreleased/new.md:5: cites {INTERNAL_REPO}#5, but this pull request is #6",
            ],
        )
        self.assertEqual(findings.warnings, [])

    def _stack_on_parent_branch(self) -> None:
        self._git("checkout", "-q", "-b", "parent")
        self._write("python/CHANGELOG.md", UPCOMING)
        self._write("python/changelog/unreleased/parent.md", _bugfix(f"- Fixed parent. ({INTERNAL_REPO}#5)"))
        self._git("add", "-A")
        self._git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "parent")
        self._write("python/changelog/unreleased/child.md", _bugfix(f"- Fixed child. ({INTERNAL_REPO}#6)"))

    def test_pr_base_limits_link_checks_to_the_stacked_pull_request(self) -> None:
        self._stack_on_parent_branch()

        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            code = self.mod.main(
                ["--root", str(self.root), "--base", "main", "--pr-number", "6", "--pr-base", "parent"]
            )

        self.assertEqual((code, stderr.getvalue()), (0, ""))

    def test_without_pr_base_a_parent_branch_fragment_fails_the_link_check(self) -> None:
        self._stack_on_parent_branch()

        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            code = self.mod.main(["--root", str(self.root), "--base", "main", "--pr-number", "6"])

        self.assertEqual(
            (code, stderr.getvalue()),
            (1, f"python/changelog/unreleased/parent.md:5: cites {INTERNAL_REPO}#5, but this pull request is #6\n"),
        )

    def test_rejects_a_non_numeric_pr_number(self) -> None:
        self.assertEqual(
            self._main("--base", "main", "--pr-number", "abc"),
            (2, "--pr-number must be a number, got 'abc'\n"),
        )


RELEASED_FOLDER_ERROR = (
    "python/changelog/v1.0.0 is already released and cannot change. "
    "Add notes under python/changelog/unreleased/."
)
RELEASED_SECTION_ERROR = (
    "python/CHANGELOG.md: ## v1.0.0 is already released and cannot change. "
    "Add notes under python/changelog/unreleased/."
)
RELEASED_FOLDER_WARNING = (
    "python/changelog/v1.0.0 is already released; "
    "changelog:edit-released-versions allows changing it."
)
RELEASED_SECTION_WARNING = (
    "python/CHANGELOG.md: ## v1.0.0 is already released; "
    "changelog:edit-released-versions allows changing it."
)


class ReleasedEditsOverrideTests(_GitRepoTestCase):
    def setUp(self) -> None:
        super().setUp()
        self._write("python/CHANGELOG.md", UPCOMING)
        self._write("python/changelog/v1.0.0/shipped.md", _bugfix(f"- Fixed shipped. ({INTERNAL_REPO}#1)"))
        self._write("python/changelog/v1.0.0/other.md", _bugfix(f"- Fixed other. ({INTERNAL_REPO}#5)"))
        self._write("python/changelog/unreleased/pending.md", _bugfix("- Fixed pending without a link."))
        self.mod.render_changelogs(self.root)
        self._commit_base()

    def _edit_released_version(self) -> None:
        self._git("mv", "python/changelog/unreleased/pending.md", "python/changelog/v1.0.0/pending.md")
        self.mod.render_changelogs(self.root)

    def _validate(self, **kwargs: bool):
        return self.mod.validate_against_base(self.root, "main", **kwargs)

    def test_released_version_edit_fails_by_default(self) -> None:
        self._edit_released_version()

        self.assertEqual(
            self.mod.validate(self.root, base="main"),
            [RELEASED_FOLDER_ERROR, RELEASED_SECTION_ERROR],
        )

    def test_allow_released_edits_reports_a_released_version_edit_as_a_warning(self) -> None:
        self._edit_released_version()

        findings = self._validate(allow_released_edits=True)

        self.assertEqual(
            (findings.errors, findings.warnings),
            ([], [RELEASED_FOLDER_WARNING, RELEASED_SECTION_WARNING]),
        )

    def test_allow_released_edits_accepts_deleting_a_released_version_once(self) -> None:
        self._git("rm", "-q", "-r", "python/changelog/v1.0.0")
        self._write("python/CHANGELOG.md", UPCOMING)

        self.assertEqual(
            self.mod.validate(self.root, base="main"),
            [RELEASED_FOLDER_ERROR, RELEASED_SECTION_ERROR],
        )
        findings = self._validate(allow_released_edits=True)
        self.assertEqual(
            (findings.errors, findings.warnings),
            ([], [RELEASED_FOLDER_WARNING, RELEASED_SECTION_WARNING]),
        )

    def test_deleting_a_component_is_a_released_edit(self) -> None:
        self._git("rm", "-q", "-r", "python")

        self.assertEqual(self.mod.validate(self.root, base="main"), [RELEASED_FOLDER_ERROR])
        self.assertEqual(self.mod.validate(self.root, base="main", allow_released_edits=True), [])

    def test_allow_released_edits_keeps_the_new_section_check(self) -> None:
        changelog = self.root / "python/CHANGELOG.md"
        changelog.write_text(
            changelog.read_text(encoding="utf-8").replace("## v1.0.0", "## v9.9.9\n\n## v1.0.0", 1),
            encoding="utf-8",
        )

        self.assertEqual(
            self.mod.validate(self.root, base="main", allow_released_edits=True),
            [
                "python/CHANGELOG.md: ## v9.9.9 is new and needs a "
                "python/changelog/v9.9.9/ folder moved from unreleased/."
            ],
        )

    def test_allow_released_edits_keeps_the_new_version_folder_check(self) -> None:
        (self.root / "python/changelog/v1.1.0").mkdir(parents=True)
        self._git("mv", "python/changelog/unreleased/pending.md", "python/changelog/v1.1.0/renamed.md")
        self.mod.render_changelogs(self.root)

        self.assertEqual(
            self.mod.validate(self.root, base="main", allow_released_edits=True),
            [
                "python/changelog/v1.1.0/renamed.md: a new release folder holds fragment files "
                "that are added or moved unchanged from python/changelog/unreleased/."
            ],
        )

    def test_environment_variable_and_flag_turn_on_the_override(self) -> None:
        self._edit_released_version()
        expected = (
            0,
            f"warning: {RELEASED_FOLDER_WARNING}\nwarning: {RELEASED_SECTION_WARNING}\n",
        )
        cases = {
            "CHANGELOG_ALLOW_RELEASED_EDITS": ({"CHANGELOG_ALLOW_RELEASED_EDITS": "1"}, []),
            "--allow-released-edits": ({}, ["--allow-released-edits"]),
        }
        for name, (env, flags) in cases.items():
            with self.subTest(name), unittest.mock.patch.dict(os.environ, env):
                self.assertEqual(self._main("--base", "main", *flags), expected)

    def test_removed_flag_is_rejected(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.mod.main(["--root", str(self.root), "--allow-new-release-fragments"])

    def test_released_version_fragments_need_a_link_under_the_override(self) -> None:
        self._write("python/changelog/v1.0.0/added.md", _bugfix("- Fixed added."))
        self._write(
            "python/changelog/v1.0.0/other.md",
            _bugfix(f"- Fixed other. ({INTERNAL_REPO}#5)", "- Fixed more."),
        )
        self._git("mv", "python/changelog/unreleased/pending.md", "python/changelog/v1.0.0/pending.md")
        self.mod.render_changelogs(self.root)

        self.assertEqual(
            self._main("--base", "main", "--pr-number", "9", "--allow-released-edits"),
            (
                1,
                f"warning: {RELEASED_FOLDER_WARNING}\n"
                f"warning: {RELEASED_SECTION_WARNING}\n"
                f"python/changelog/v1.0.0/other.md:6: bullet has no ({INTERNAL_REPO}#N) link at the end\n"
                f"python/changelog/v1.0.0/added.md:5: bullet has no ({INTERNAL_REPO}#N) link at the end\n",
            ),
        )


class ValidateNewVersionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def _validate(self, *entries) -> list[str]:
        diff = [self.mod.DiffEntry(*entry) for entry in entries]
        return self.mod._validate_new_version("python", "5.3.0", diff)

    def test_moved_and_added_fragments_pass(self) -> None:
        self.assertEqual(
            self._validate(
                ("R100", "python/changelog/5.3.0/moved.md", "python/changelog/unreleased/moved.md"),
                ("A", "python/changelog/5.3.0/added.md", None),
                ("A", "python/changelog/5.3.0/.release", None),
            ),
            [],
        )

    def test_edited_or_renamed_fragments_are_errors(self) -> None:
        errors = self._validate(
            ("R90", "python/changelog/5.3.0/edited.md", "python/changelog/unreleased/edited.md"),
            ("R100", "python/changelog/5.3.0/other.md", "python/changelog/unreleased/different.md"),
            ("M", "python/changelog/5.3.0/modified.md", None),
        )

        self.assertEqual(len(errors), 3)


class DeferredFragmentsTests(_GitRepoTestCase):
    def setUp(self) -> None:
        super().setUp()
        for component in ("odbc", "python"):
            self._write(f"{component}/CHANGELOG.md", UPCOMING)
            self._write(f"{component}/changelog/unreleased/shipped.md", _bugfix(f"- Fixed shipped. ({INTERNAL_REPO}#1)"))
            self._write(f"{component}/changelog/unreleased/later.md", _bugfix(f"- Fixed later. ({INTERNAL_REPO}#2)"))
        self._commit_base()

    def _cut(self, component: str, version: str, release_text: str | None = None) -> None:
        changelog = f"{component}/changelog"
        (self.root / changelog / version).mkdir()
        self._git("mv", f"{changelog}/unreleased/shipped.md", f"{changelog}/{version}/shipped.md")
        if release_text is not None:
            self._write(f"{changelog}/{version}/.release", release_text)
        self.mod.render_changelogs(self.root)

    def test_new_odbc_release_fails_when_it_leaves_a_fragment_without_a_deferred_line(self) -> None:
        self._cut("odbc", "v4.6.0")

        self.assertEqual(
            self.mod.validate(self.root, base="main"),
            [
                "odbc/changelog/unreleased/later.md: the new v4.6.0 release leaves this fragment "
                "unreleased without a 'deferred: later.md' line in odbc/changelog/v4.6.0/.release; "
                "move it into the release folder or add the line"
            ],
        )

    def test_deferred_line_keeps_a_fragment_unreleased_next_to_the_date(self) -> None:
        self._cut("odbc", "v4.6.0", "date: December 15, 2026\ndeferred: later.md\n")

        self.assertEqual(self.mod.validate(self.root, base="main"), [])
        self.assertIn(
            "## v4.6.0 (December 15, 2026)\n",
            (self.root / "odbc/CHANGELOG.md").read_text(encoding="utf-8"),
        )

    def test_new_release_of_another_component_needs_no_deferred_lines(self) -> None:
        self._cut("python", "5.3.0")

        self.assertEqual(self.mod.validate(self.root, base="main"), [])

    def test_fragment_added_after_the_release_is_on_the_base_needs_no_deferred_line(self) -> None:
        self._cut("odbc", "v4.6.0", "deferred: later.md\n")
        self._commit_base()
        self._write("odbc/changelog/unreleased/newer.md", _bugfix(f"- Fixed newer. ({INTERNAL_REPO}#3)"))

        self.assertEqual(self.mod.validate(self.root, base="main"), [])

    def test_fragment_the_change_adds_next_to_a_new_release_needs_no_deferred_line(self) -> None:
        self._cut("odbc", "v4.6.0", "deferred: later.md\n")
        self._write("odbc/changelog/unreleased/newer.md", _bugfix(f"- Fixed newer. ({INTERNAL_REPO}#3)"))

        self.assertEqual(self.mod.validate(self.root, base="main"), [])

    def test_freeze_ignored_release_accepts_a_late_note_without_deferred_lines(self) -> None:
        self._cut("odbc", "v4.6.0", "deferred: later.md\n")
        self._write("odbc/changelog/unreleased/newer.md", _bugfix(f"- Fixed newer. ({INTERNAL_REPO}#3)"))
        self._commit_base()
        self._write("scripts/changelog_freeze_ignore.txt", "odbc/v4.6.0\n")
        self._write("odbc/changelog/v4.6.0/late.md", _bugfix(f"- Fixed late. ({INTERNAL_REPO}#4)"))
        self.mod.render_changelogs(self.root)

        self.assertEqual(self.mod.validate(self.root, base="main"), [])

    def test_release_file_rejects_malformed_deferred_lines(self) -> None:
        self._cut("odbc", "v4.6.0", "deferred: later.md\ndeferred: later.md\ndeferred: Notes.txt\nowner: me\n")
        release_file = self.root / "odbc/changelog/v4.6.0/.release"

        self.assertEqual(
            self.mod.validate_tree(self.root),
            [
                f"{release_file}:2: later.md is deferred more than once",
                f"{release_file}:3: deferred must name a <slug>.md fragment",
                f"{release_file}:4: only date and deferred fields are allowed in .release",
            ],
        )


class FreezeIgnoreTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        env = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith(("GIT_", "CHANGELOG_"))
        }
        env["GIT_CONFIG_GLOBAL"] = os.devnull
        env_patch = unittest.mock.patch.dict(os.environ, env, clear=True)
        env_patch.start()
        self.addCleanup(env_patch.stop)
        self._git("init", "-q", "-b", "main")
        self._write("python/changelog/5.3.0/shipped.md", _bugfix(f"- Fixed shipped. ({INTERNAL_REPO}#1)"))
        self._write("python/changelog/unreleased/late.md", _bugfix(f"- Fixed late. ({INTERNAL_REPO}#2)"))
        self._write("python/CHANGELOG.md", UPCOMING)
        self.mod.render_changelogs(self.root)
        self._git("add", "-A")
        self._git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "base")

    def _git(self, *args: str) -> None:
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def _write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def _move_late_note_into_release(self) -> None:
        self._git("mv", "python/changelog/unreleased/late.md", "python/changelog/5.3.0/late.md")
        self.mod.render_changelogs(self.root)

    def test_moving_a_note_into_a_released_folder_is_an_error_by_default(self) -> None:
        self._move_late_note_into_release()

        errors = self.mod.validate(self.root, base="main")

        self.assertIn(
            "python/changelog/5.3.0 is already released and cannot change. "
            "Add notes under python/changelog/unreleased/.",
            errors,
        )
        self.assertTrue(any("## 5.3.0 is already released" in error for error in errors))

    def test_listed_release_accepts_a_moved_note(self) -> None:
        self._write("scripts/changelog_freeze_ignore.txt", "python/5.3.0\n")
        self._move_late_note_into_release()

        self.assertEqual(self.mod.validate(self.root, base="main"), [])

    def test_listed_release_still_rejects_editing_a_shipped_note(self) -> None:
        self._write("scripts/changelog_freeze_ignore.txt", "python/5.3.0  # until tagged\n")
        self._write("python/changelog/5.3.0/shipped.md", _bugfix(f"- Fixed shipped again. ({INTERNAL_REPO}#1)"))
        self.mod.render_changelogs(self.root)

        errors = self.mod.validate(self.root, base="main")

        self.assertEqual(len(errors), 1)
        self.assertIn("python/changelog/5.3.0/shipped.md", errors[0])

    def test_listing_one_release_leaves_others_frozen(self) -> None:
        self._write("scripts/changelog_freeze_ignore.txt", "python/5.4.0\n")
        self._move_late_note_into_release()

        errors = self.mod.validate(self.root, base="main")

        self.assertTrue(any("python/changelog/5.3.0 is already released" in error for error in errors))


class VersionSortKeyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = _load()

    def newest_first(self, names: list[str]) -> list[str]:
        return sorted(names, key=self.mod.version_sort_key, reverse=True)

    def test_orders_core_versions_numerically(self) -> None:
        self.assertEqual(
            self.newest_first(["v4.3.9", "v4.10.0", "v4.4.0", "5.0.0"]),
            ["5.0.0", "v4.10.0", "v4.4.0", "v4.3.9"],
        )

    def test_final_release_is_newer_than_its_prereleases(self) -> None:
        self.assertEqual(
            self.newest_first(["v4.4.0-rc1", "v4.4.0", "v4.4.0-rc2", "v4.3.9"]),
            ["v4.4.0", "v4.4.0-rc2", "v4.4.0-rc1", "v4.3.9"],
        )

    def test_counters_after_a_label_compare_as_numbers(self) -> None:
        for template in ("v4.4.0-rc{}", "v4.4.0-rc.{}", "5.0.0-RC{}"):
            names = [template.format(n) for n in (10, 2, 1, 11, 9)]
            with self.subTest(template):
                self.assertEqual(
                    self.newest_first(names),
                    [template.format(n) for n in (11, 10, 9, 2, 1)],
                )

    def test_labels_compare_without_regard_to_case(self) -> None:
        self.assertEqual(
            self.newest_first(["v4.4.0-alpha.1", "v4.4.0-RC1", "v4.4.0-beta2"]),
            ["v4.4.0-RC1", "v4.4.0-beta2", "v4.4.0-alpha.1"],
        )

    def test_a_prerelease_of_a_later_core_version_is_newer_than_an_earlier_final(self) -> None:
        self.assertEqual(
            self.newest_first(["v4.4.0", "v4.5.0-rc1", "v4.3.0"]),
            ["v4.5.0-rc1", "v4.4.0", "v4.3.0"],
        )

    def test_build_metadata_does_not_change_the_order(self) -> None:
        self.assertEqual(
            self.mod.version_sort_key("v4.4.0+build5"),
            self.mod.version_sort_key("v4.4.0"),
        )
        self.assertEqual(
            self.mod.version_sort_key("v4.4.0-rc1+build5"),
            self.mod.version_sort_key("v4.4.0-rc1"),
        )
        self.assertEqual(
            self.newest_first(["v4.4.0-rc1+build5", "v4.4.0+build5", "v4.4.0-rc2", "v4.3.0"]),
            ["v4.4.0+build5", "v4.4.0-rc2", "v4.4.0-rc1+build5", "v4.3.0"],
        )

    def test_orders_mixed_prerelease_separator_styles_and_numeric_identifiers(self) -> None:
        self.assertEqual(
            self.mod.version_sort_key("v4.4.0-rc1"),
            self.mod.version_sort_key("v4.4.0-rc.1"),
        )
        self.assertEqual(
            self.newest_first(["v4.4.0-1", "v4.4.0-rc1", "v4.4.0-rc.2", "v4.4.0-rc10"]),
            ["v4.4.0-rc10", "v4.4.0-rc.2", "v4.4.0-rc1", "v4.4.0-1"],
        )
        self.assertEqual(
            self.newest_first(["v4.4.0-rc.1", "v4.4.0-rc2"]),
            ["v4.4.0-rc2", "v4.4.0-rc.1"],
        )

    def test_non_matching_strings_sort_below_valid_versions(self) -> None:
        for bad in ("not-a-version", "v4.4.0\n", "4.4.1\u0660", "4.4"):
            with self.subTest(bad):
                self.assertEqual(self.mod.version_sort_key(bad), (0, 0, 0, (0,)))
                self.assertLess(
                    self.mod.version_sort_key(bad),
                    self.mod.version_sort_key("0.0.0-alpha1"),
                )


if __name__ == "__main__":
    unittest.main()
