"""Unit tests for scripts/check_added_lines.py.

Run with:
    python3 -m unittest scripts/test_check_added_lines.py -v
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "check_added_lines.py"


def _load():
    spec = importlib.util.spec_from_file_location("check_added_lines", MODULE_PATH)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


mod = _load()
TOKEN = mod.EXCLUDED_DIR


def _line(path: str, text: str, number: int = 1):
    return mod.AddedLine(path, number, text)


def _messages(findings) -> list[str]:
    return [str(f) for f in findings]


class ScopeTests(unittest.TestCase):
    def test_dot_selects_root_level_files_only(self) -> None:
        scope = mod.Scope(folders=(".", "python"), excluded=("python/tests",))

        self.assertTrue(scope.contains("README.md"))
        self.assertTrue(scope.contains("python/src/a.py"))
        self.assertFalse(scope.contains("python/tests/test_a.py"))
        self.assertFalse(scope.contains("dotnet/a.cs"))

    def test_extensions_filter(self) -> None:
        scope = mod.Scope(folders=("tests",), extensions=frozenset({".py"}))

        self.assertTrue(scope.contains("tests/a.py"))
        self.assertFalse(scope.contains("tests/a.md"))


class ParseUnifiedDiffTests(unittest.TestCase):
    def test_tracks_new_line_numbers_and_header_lookalikes(self) -> None:
        diff = (
            "diff --git a/x.sql b/x.sql\n"
            "--- a/x.sql\n"
            "+++ b/x.sql\n"
            "@@ -3,2 +3,3 @@\n"
            "--- an old SQL comment\n"
            "-removed\n"
            "+++ a new SQL comment\n"
            "+added\n"
            "+third\n"
            "diff --git a/gone.txt b/gone.txt\n"
            "--- a/gone.txt\n"
            "+++ /dev/null\n"
            "@@ -1 +0,0 @@\n"
            "-bye\n"
        )

        added, removed = mod.parse_unified_diff(diff)

        self.assertEqual(
            added,
            [_line("x.sql", "++ a new SQL comment", 3), _line("x.sql", "added", 4), _line("x.sql", "third", 5)],
        )
        self.assertEqual(removed, ["-- an old SQL comment", "removed", "bye"])


class TodoTests(unittest.TestCase):
    def _check(self, lines, removed=frozenset(), root=ROOT):
        return _messages(mod.check_todo(lines, set(removed), root))

    def test_todo_without_ticket_is_an_error(self) -> None:
        self.assertEqual(
            self._check([_line("sf_core/src/a.rs", "// TODO: revisit", 7)]),
            ["sf_core/src/a.rs:7: TODO/FIXME must cite a Jira ticket, e.g. TODO(SNOW-123456)"],
        )

    def test_ticket_bd_reference_and_lowercase_pass(self) -> None:
        lines = [
            _line("sf_core/src/a.rs", "// TODO(SNOW-482913): revisit"),
            _line("python/a.py", "# FIXME SNOW-1 later"),
            _line("python/a.py", "# TODO BD#12 tracks this"),
            _line("python/a.py", "todo_items = []"),
            _line("python/a.py", "TODO_ITEMS = []"),
        ]
        self.assertEqual(self._check(lines), [])

    def test_moved_todo_is_not_new(self) -> None:
        self.assertEqual(
            self._check([_line("jdbc/A.java", "    // TODO: keep")], removed={"// TODO: keep"}), []
        )

    def test_out_of_scope_paths_are_ignored(self) -> None:
        lines = [
            _line("dotnet/src/A.cs", "// TODO: x"),
            _line("scripts/a.py", "# TODO: x"),
            _line(".claude/rules/a.md", "TODO: x"),
            _line("nodejs/tests/_old-driver-reference/a.js", "// TODO: x"),
        ]
        self.assertEqual(self._check(lines), [])

    def test_markdown_fence_examples_are_ignored(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "doc").mkdir()
            (root / "doc" / "a.md").write_text("TODO: real\n```rust\n// TODO: example\n```\n", encoding="utf-8")

            findings = self._check(
                [_line("doc/a.md", "TODO: real", 1), _line("doc/a.md", "// TODO: example", 3)], root=root
            )

        self.assertEqual(findings, ["doc/a.md:1: TODO/FIXME must cite a Jira ticket, e.g. TODO(SNOW-123456)"])


class MockDomainTests(unittest.TestCase):
    def test_flags_test_and_example_hosts(self) -> None:
        lines = [
            _line("nodejs/tests/unit/a.test.ts", "nock('https://test.com').post('/x')", 2),
            _line("python/tests/unit/test_a.py", "url='https://idp.example.com/sso'", 3),
        ]
        self.assertEqual(
            _messages(mod.check_mock_domain(lines)),
            [
                "nodejs/tests/unit/a.test.ts:2: test.com in a test; mock and intercepted URLs use a snowflake.com host",
                "python/tests/unit/test_a.py:3: idp.example.com in a test; mock and intercepted URLs use a snowflake.com host",
            ],
        )

    def test_emails_lookalikes_and_other_trees_pass(self) -> None:
        lines = [
            _line("python/tests/unit/test_a.py", "user='bob@example.com'"),
            _line("python/tests/unit/test_a.py", "host='mytest.com.snowflake.com'"),
            _line("python/tests/unit/test_a.py", "host='latest.community'"),
            _line("python/src/a.py", "url='https://example.com'"),
            _line("nodejs/tests/_old-driver-reference/a.js", "url='https://test.com'"),
        ]
        self.assertEqual(mod.check_mock_domain(lines), [])


class MirrorPathTests(unittest.TestCase):
    def test_flags_public_files_only(self) -> None:
        lines = [
            _line("sf_core/src/a.rs", f"/// see features/auth/{TOKEN}/oauth.md", 4),
            _line("README.md", f"`{TOKEN}`", 9),
            _line("ci/mirroring/copy.bara.sky", f'"{TOKEN}/**"'),
            _line(f"python/{TOKEN}/notes.md", f"{TOKEN} notes"),
            _line("python/a.py", "# no mirror here: NoMirror, nomirror"),
        ]
        self.assertEqual(
            [f"{f.path}:{f.line}" for f in mod.check_mirror_path(lines)], ["sf_core/src/a.rs:4", "README.md:9"]
        )
        self.assertNotIn(TOKEN, mod.check_mirror_path(lines)[0].message)


class ActionRefTests(unittest.TestCase):
    def test_reports_each_new_remote_ref_once(self) -> None:
        lines = [
            _line(".github/workflows/a.yml", "      - uses: actions/attest@v4", 5),
            _line(".github/workflows/b.yml", "        uses: 'actions/attest@v4'", 6),
            _line(".github/workflows/a.yml", "      - uses: actions/checkout@v7"),
            _line(".github/workflows/a.yml", "      - uses: ./.github/actions/cargo-cache"),
            _line(".github/actions/x/action.yml", "      uses: docker://alpine:3"),
        ]

        findings = mod.check_action_refs(lines, {"actions/checkout@v7"})

        self.assertEqual([(f.path, f.line, f.warning) for f in findings], [(".github/workflows/a.yml", 5, True)])
        self.assertIn("actions/attest@v4", findings[0].message)


class WeakTsfnTests(unittest.TestCase):
    def test_requires_an_explicit_weak_setting_per_chain(self) -> None:
        text = (
            "let a = f.build_threadsafe_function::<()>()\n"
            "    .weak::<true>()\n"
            "    .build()?;\n"
            "let b = g.build_threadsafe_function().build()?;\n"
            "let c = h.build_threadsafe_function().weak::<false>().build()?;\n"
        )
        self.assertEqual(
            [(f.path, f.line) for f in mod.check_weak_tsfn("nodejs_bridge/src/a.rs", text)],
            [("nodejs_bridge/src/a.rs", 4)],
        )

    def test_repository_sources_pass(self) -> None:
        for path in sorted((ROOT / "nodejs_bridge" / "src").rglob("*.rs")):
            with self.subTest(path=path.name):
                self.assertEqual(mod.check_weak_tsfn(str(path), path.read_text(encoding="utf-8")), [])


class PrMetadataTests(unittest.TestCase):
    def test_flags_every_surface_without_repeating_the_token(self) -> None:
        findings = mod.check_pr_metadata(
            title=f"Move docs to {TOKEN}",
            body="Summary",
            branch=f"user/{TOKEN.lower()}",
            commits=[{"sha": "0123456789abcdef", "message": f"relocate under {TOKEN}/"}],
            action_refs=[],
        )

        self.assertEqual([f.path for f in findings], ["PR title", "commit 012345678"])
        self.assertTrue(all(TOKEN not in str(f) for f in findings))

    def test_new_action_refs_need_an_allowlist_acknowledgement(self) -> None:
        def check(body: str) -> list[str]:
            return [
                f.path
                for f in mod.check_pr_metadata(
                    title="t", body=body, branch="b", commits=[], action_refs=["actions/attest@v4"]
                )
            ]

        self.assertEqual(check("Summary"), ["PR description"])
        self.assertEqual(check("Allowlisted in snowflakedb/self-serve-snowflakedb#12"), [])
        self.assertEqual(check("Already on default_actions.yml."), [])


class GitIntegrationTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env["GIT_CONFIG_GLOBAL"] = os.devnull
        env_patch = unittest.mock.patch.dict(os.environ, env, clear=True)
        env_patch.start()
        self.addCleanup(env_patch.stop)
        self._git("init", "-q", "-b", "main")
        self._write("python/a.py", "# TODO: old\nx = 1\n")
        self._write(".github/workflows/a.yml", "steps:\n  - uses: actions/checkout@v7\n")
        self._git("add", "-A")
        self._git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "base")
        self._git("checkout", "-q", "-b", "feature")

    def _git(self, *args: str) -> None:
        subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

    def _write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def test_checks_only_lines_added_since_the_base(self) -> None:
        self._write("python/a.py", "# TODO: old\nx = 2  # TODO: new\n")
        self._write("python/b.py", "# TODO: untracked\n")
        self._write(".github/workflows/a.yml", "steps:\n  - uses: actions/checkout@v7\n  - uses: actions/attest@v4\n")

        findings = _messages(mod.check_files(self.root, "main", []))

        self.assertEqual(
            findings,
            [
                "python/a.py:2: TODO/FIXME must cite a Jira ticket, e.g. TODO(SNOW-123456)",
                "python/b.py:1: TODO/FIXME must cite a Jira ticket, e.g. TODO(SNOW-123456)",
                "warning: .github/workflows/a.yml:3: actions/attest@v4 is new to this repository; snowflakedb "
                "CI runs it only once it is on the org allowlist, and CI requires the PR description to say so",
            ],
        )
        self.assertEqual(_messages(mod.check_files(self.root, "main", ["python/b.py"]))[0][:12], "python/b.py:")

    def test_pr_metadata_mode_reads_environment_and_commits(self) -> None:
        self._write(".github/workflows/a.yml", "steps:\n  - uses: actions/attest@v4\n")
        commits = self.root / "commits.jsonl"
        commits.write_text(json.dumps({"sha": "abc", "message": "ok"}) + "\n", encoding="utf-8")
        stderr = io.StringIO()
        env = {"PR_TITLE": "t", "PR_BODY": "Summary", "PR_BRANCH": "feature"}

        with unittest.mock.patch.dict(os.environ, env), contextlib.redirect_stderr(stderr):
            code = mod.main(["--root", str(self.root), "--base", "main", "--pr-metadata", "--commits", str(commits)])

        self.assertEqual(code, 1)
        self.assertIn("PR description: this PR changes GitHub Action refs (actions/attest@v4)", stderr.getvalue())

    def test_unknown_base_exits_2(self) -> None:
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            code = mod.main(["--root", str(self.root), "--base", "no-such-ref"])

        self.assertEqual((code, stderr.getvalue()), (2, "unknown git revision 'no-such-ref'\n"))


if __name__ == "__main__":
    unittest.main()
