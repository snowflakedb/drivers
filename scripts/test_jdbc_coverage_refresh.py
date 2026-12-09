"""Unit tests for scripts/jdbc_coverage_refresh.py.

Run with:
    python3 -m unittest scripts/test_jdbc_coverage_refresh.py -v
"""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "jdbc_coverage_refresh", ROOT / "scripts" / "jdbc_coverage_refresh.py"
)
refresh = importlib.util.module_from_spec(spec)
assert spec.loader is not None
sys.modules[spec.name] = refresh
spec.loader.exec_module(refresh)

CONN_TEST = "jdbc/src/test/java/net/snowflake/client/api/connection/ConnectionTests.java"
STMT_TEST = "jdbc/src/test/java/net/snowflake/client/api/statement/StatementTests.java"
CONN_MAIN = "jdbc/src/main/java/net/snowflake/client/api/connection/SnowflakeConnection.java"

CATALOG_TEXT = f"""\
title: JDBC Driver Test Coverage
summary:
  total_tests: 4
  total_test_files: 2
tests:
  api.connection.ConnectionIT.java:
  - test_name: shouldSetSessionParameter
    ud_tests:
    - {CONN_TEST}#sessionParameterIsSet
    status: mapped
  - test_name: getSessionParameterReturnsNull
    ud_tests: []
    gaps:
    - 'Missing implementation: SnowflakeConnection.getSessionParameter(String) is absent in UD.'
  - test_name: rowsAreLimitedBySetMaxRows
    ud_tests: []
  api.statement.StatementIT.java:
  - test_name: cancelStopsQuery
    ud_tests: []
    status: not-applicable
"""

CONN_TEST_SRC = """\
class ConnectionTests {
  @Test
  void sessionParameterIsSet() {
  }
}
"""

CONN_MAIN_SRC = """\
public interface SnowflakeConnection {
  String getSessionId();
}
"""


class TempRepo:
    def __init__(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "t@example.com")
        self.git("config", "user.name", "t")

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=self.root, check=True, capture_output=True, text=True
        ).stdout

    def write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def read(self, rel: str) -> str:
        return (self.root / rel).read_text(encoding="utf-8")

    def commit_all(self, message: str) -> None:
        self.git("add", "-A")
        self.git("commit", "-q", "-m", message)

    def run(self, **kwargs):
        repo = refresh.Repo(self.root)
        base = repo.resolve_base("main")
        change = refresh.collect_change(repo, base)
        options = dict(apply=False, audit_all=False, old_driver=refresh.OldDriver(None))
        options.update(kwargs)
        return refresh.analyse(repo, change, **options)

    def cleanup(self) -> None:
        self._tmp.cleanup()


def of(findings, kind: str):
    return [f for f in findings if f.kind == kind]


class Helpers(unittest.TestCase):
    def test_tokens_split_camel_case_and_drop_stopwords(self) -> None:
        self.assertEqual(refresh.tokens("shouldSetSessionParameter"), {"set", "session", "parameter"})
        self.assertEqual(refresh.tokens("test_max_rows"), {"max", "rows"})

    def test_class_of_key(self) -> None:
        self.assertEqual(refresh.class_of_key("api.connection.ConnectionIT.java"), "ConnectionIT")

    def test_java_test_methods_ignores_helpers(self) -> None:
        text = textwrap.dedent(
            """\
            class T {
              @Test
              void a() {}
              void helper() {}
              @ParameterizedTest
              @ValueSource(strings = {
                "x",
              })
              void b(String s) {}
            }
            """
        )
        self.assertEqual(set(refresh.java_test_methods(text)), {"a", "b"})

    def test_skip_reason_method_and_class(self) -> None:
        method = "class T {\n  @Test\n  @SkipNewDriver(\"BD#x\")\n  void a() {}\n  @Test\n  void b() {}\n}\n"
        self.assertEqual(refresh.skip_reason(method, "T.java", "a"), "@SkipNewDriver")
        self.assertIsNone(refresh.skip_reason(method, "T.java", "b"))
        klass = "@Disabled\nclass T {\n  @Test\n  void a() {}\n}\n"
        self.assertEqual(refresh.skip_reason(klass, "T.java", "a"), "@Disabled")
        platform = "@DisabledOnGCP\nclass T {\n  @Test\n  void a() {}\n}\n"
        self.assertIsNone(refresh.skip_reason(platform, "T.java", "a"))

    def test_skip_reason_is_scoped_to_the_owning_class(self) -> None:
        text = (
            "@Disabled\nclass Helper {}\n"
            "class T {\n  @Test\n  void a() {}\n}\n"
            "@Disabled\nclass Later {\n  @Test\n  void b() {}\n}\n"
        )
        self.assertIsNone(refresh.skip_reason(text, "T.java", "a"))
        self.assertEqual(refresh.skip_reason(text, "T.java", "b"), "@Disabled")

    def test_skip_reason_covers_nested_and_enclosing_classes(self) -> None:
        text = (
            "@Disabled\nclass Outer {\n  class Open {\n    @Test\n    void a() {}\n  }\n"
            "  @Test\n  void b() {}\n}\n"
        )
        self.assertEqual(refresh.skip_reason(text, "T.java", "a"), "@Disabled")
        self.assertEqual(refresh.skip_reason(text, "T.java", "b"), "@Disabled")
        sibling = (
            "class Outer {\n  @Disabled\n  class Off {\n    @Test\n    void a() {}\n  }\n"
            "  @Test\n  void b() {}\n}\n"
        )
        self.assertIsNone(refresh.skip_reason(sibling, "T.java", "b"))

    def test_rust_test_methods(self) -> None:
        text = (
            "fn helper() {}\n#[test]\nfn plain() {}\n"
            "#[tokio::test]\n#[ignore]\nasync fn slow() {}\n"
            "#[derive(Debug)]\nstruct S;\nfn after_struct() {}\n"
        )
        self.assertEqual(set(refresh.rust_test_methods(text)), {"plain", "slow"})

    def test_skip_reason_rust_ignore_carries_reason(self) -> None:
        text = '#[test]\n#[ignore = "needs VPN"]\nfn vpn_case() {}\n'
        self.assertEqual(refresh.skip_reason(text, "x.rs", "vpn_case"), '#[ignore = "needs VPN"]')

    def test_find_decl_skips_calls(self) -> None:
        text = "class T {\n  void x() { return foo(); }\n  int y() {\n    return foo();\n  }\n}\n"
        self.assertIsNone(refresh.find_decl(text, "T.java", "foo"))
        self.assertEqual(refresh.find_decl(text, "T.java", "y"), 2)


class Scenarios(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = TempRepo()
        self.addCleanup(self.repo.cleanup)
        self.repo.write(refresh.CATALOG, CATALOG_TEXT)
        self.repo.write(CONN_TEST, CONN_TEST_SRC)
        self.repo.write(CONN_MAIN, CONN_MAIN_SRC)
        self.repo.commit_all("base")

    def test_clean_change_reports_nothing(self) -> None:
        findings, applied, delta = self.repo.run()
        self.assertEqual((findings, applied), ([], []))
        self.assertEqual(delta["now"]["mapped"], 1)
        self.assertEqual(delta["now"]["unmapped"], 2)

    def test_summary_drift_is_reported_and_applied(self) -> None:
        self.repo.write(refresh.CATALOG, CATALOG_TEXT.replace("total_tests: 4", "total_tests: 9"))
        findings, _, _ = self.repo.run()
        self.assertEqual(len(of(findings, "summary-drift")), 1)
        findings, applied, _ = self.repo.run(apply=True)
        self.assertEqual(of(findings, "summary-drift"), [])
        self.assertEqual(len(applied), 1)
        self.assertEqual(yaml.safe_load(self.repo.read(refresh.CATALOG))["summary"]["total_tests"], 4)

    def test_file_rename_is_followed_by_apply(self) -> None:
        new = CONN_TEST.replace("ConnectionTests", "SessionTests")
        self.repo.git("mv", CONN_TEST, new)
        findings, _, _ = self.repo.run()
        dangling = of(findings, "dangling-ref")
        self.assertEqual(len(dangling), 1)
        self.assertEqual(dangling[0].severity, "error")
        self.assertIn("moved", dangling[0].suggestion)

        findings, applied, _ = self.repo.run(apply=True)
        self.assertEqual(of(findings, "dangling-ref"), [])
        self.assertIn(f"{new}#sessionParameterIsSet", self.repo.read(refresh.CATALOG))
        self.assertEqual(len(applied), 1)

    def test_renamed_method_gets_a_hint(self) -> None:
        self.repo.write(CONN_TEST, CONN_TEST_SRC.replace("sessionParameterIsSet", "sessionParameterWasSet"))
        findings, _, _ = self.repo.run()
        dangling = of(findings, "dangling-ref")
        self.assertEqual(dangling[0].severity, "error")
        self.assertIn("sessionParameterWasSet", dangling[0].suggestion)

    def test_deleted_test_file_is_an_error(self) -> None:
        (self.repo.root / CONN_TEST).unlink()
        findings, _, _ = self.repo.run()
        self.assertEqual(of(findings, "dangling-ref")[0].severity, "error")

    def test_preexisting_dangling_ref_only_with_all(self) -> None:
        self.repo.write(
            refresh.CATALOG, CATALOG_TEXT.replace("sessionParameterIsSet", "neverExisted")
        )
        self.repo.commit_all("broken on base")
        self.assertEqual(of(self.repo.run()[0], "dangling-ref"), [])
        audit = of(self.repo.run(audit_all=True)[0], "dangling-ref")
        self.assertEqual([f.severity for f in audit], ["warning"])

    def test_skipped_mapped_test_is_flagged(self) -> None:
        self.repo.write(
            CONN_TEST,
            CONN_TEST_SRC.replace("  @Test\n", '  @Test\n  @SkipNewDriver("BD#some-entry")\n'),
        )
        findings, _, _ = self.repo.run()
        skipped = of(findings, "skipped-ref")
        self.assertEqual(len(skipped), 1)
        self.assertIn("@SkipNewDriver", skipped[0].message)

    def test_added_api_resolves_gap(self) -> None:
        self.repo.write(
            CONN_MAIN,
            CONN_MAIN_SRC.replace(
                "}", "  String getSessionParameter(String name) throws SQLException;\n}"
            ),
        )
        findings, _, _ = self.repo.run()
        resolved = of(findings, "gap-resolved")
        self.assertEqual([f.detail["old_test"] for f in resolved], ["getSessionParameterReturnsNull"])

    def test_api_already_present_on_base_is_not_this_prs_gap(self) -> None:
        self.repo.write(
            CONN_MAIN,
            CONN_MAIN_SRC.replace("}", "  String getSessionParameter(String name);\n}"),
        )
        self.repo.commit_all("api on base")
        self.repo.write(CONN_MAIN, self.repo.read(CONN_MAIN) + "// touched\n")
        self.assertEqual(of(self.repo.run()[0], "gap-resolved"), [])

    def test_new_test_matching_open_row_is_a_candidate(self) -> None:
        self.repo.write(
            STMT_TEST,
            "class StatementTests {\n  @Test\n  void limitedRowsBySetMaxRows() {}\n"
            "  @Test\n  void somethingUnrelated() {}\n}\n",
        )
        findings, _, _ = self.repo.run()
        candidates = of(findings, "unmapped-candidate")
        self.assertEqual(len(candidates), 1)
        top = candidates[0].detail["candidates"][0]
        self.assertEqual(top["old_test"], "rowsAreLimitedBySetMaxRows")
        self.assertEqual(candidates[0].detail["ud_test"], f"{STMT_TEST}#limitedRowsBySetMaxRows")

    def test_already_mapped_new_test_is_not_a_candidate(self) -> None:
        self.repo.write(
            STMT_TEST, "class StatementTests {\n  @Test\n  void limitedRowsBySetMaxRows() {}\n}\n"
        )
        self.repo.write(
            refresh.CATALOG,
            CATALOG_TEXT.replace(
                "  - test_name: rowsAreLimitedBySetMaxRows\n    ud_tests: []\n",
                "  - test_name: rowsAreLimitedBySetMaxRows\n    ud_tests:\n"
                f"    - {STMT_TEST}#limitedRowsBySetMaxRows\n    status: mapped\n",
            ).replace("total_tests: 4", "total_tests: 4"),
        )
        findings, _, delta = self.repo.run()
        self.assertEqual(of(findings, "unmapped-candidate"), [])
        self.assertEqual(delta["now"]["mapped"], 2)
        self.assertEqual(delta["base"]["mapped"], 1)

    def test_changed_row_hygiene(self) -> None:
        self.repo.write(
            refresh.CATALOG,
            CATALOG_TEXT.replace(
                "  - test_name: rowsAreLimitedBySetMaxRows\n    ud_tests: []\n",
                "  - test_name: rowsAreLimitedBySetMaxRows\n    ud_tests: []\n    status: mapped\n",
            ),
        )
        findings, _, _ = self.repo.run()
        hygiene = of(findings, "status-hygiene")
        self.assertEqual([f.severity for f in hygiene], ["error"])

    def test_removed_row_is_reported(self) -> None:
        text = CATALOG_TEXT.replace(
            "  - test_name: rowsAreLimitedBySetMaxRows\n    ud_tests: []\n", ""
        ).replace("total_tests: 4", "total_tests: 3")
        self.repo.write(refresh.CATALOG, text)
        findings, _, delta = self.repo.run()
        self.assertEqual(len(of(findings, "row-removed")), 1)
        self.assertEqual((delta["rows_base"], delta["rows_now"]), (4, 3))


class BridgeAndRust(unittest.TestCase):
    BRIDGE = "jdbc_bridge/src/sflogger_layer.rs"
    BRIDGE_SRC = "#[test]\nfn should_deliver_wrapper_round_trip_verbatim() {}\n"

    def setUp(self) -> None:
        self.repo = TempRepo()
        self.addCleanup(self.repo.cleanup)
        self.repo.write(
            refresh.CATALOG,
            "summary:\n  total_tests: 2\n  total_test_files: 1\ntests:\n  jdbc.LoggerIT.java:\n"
            "  - test_name: deliversWrapperRoundTrip\n    ud_tests:\n"
            f"    - {self.BRIDGE}#should_deliver_wrapper_round_trip_verbatim\n    status: mapped\n"
            "  - test_name: dropsOldMessages\n    ud_tests: []\n",
        )
        self.repo.write(self.BRIDGE, self.BRIDGE_SRC)
        self.repo.commit_all("base")

    def test_renamed_jdbc_bridge_file_is_a_dangling_ref(self) -> None:
        self.repo.git("mv", self.BRIDGE, "jdbc_bridge/src/logger_layer.rs")
        findings, _, _ = self.repo.run()
        dangling = of(findings, "dangling-ref")
        self.assertEqual([f.severity for f in dangling], ["error"])
        findings, applied, _ = self.repo.run(apply=True)
        self.assertEqual(of(findings, "dangling-ref"), [])
        self.assertIn("jdbc_bridge/src/logger_layer.rs#should_deliver", self.repo.read(refresh.CATALOG))
        self.assertEqual(len(applied), 1)

    def test_new_rust_test_can_be_a_candidate(self) -> None:
        self.repo.write(
            "sf_core/tests/logging.rs", "#[test]\nfn drops_old_messages() {}\n#[test]\nfn unrelated() {}\n"
        )
        findings, _, _ = self.repo.run()
        candidates = of(findings, "unmapped-candidate")
        self.assertEqual([c.detail["ud_test"] for c in candidates], ["sf_core/tests/logging.rs#drops_old_messages"])

    def test_ignore_added_by_this_change_is_an_error(self) -> None:
        self.repo.write(self.BRIDGE, "#[test]\n#[ignore]\nfn should_deliver_wrapper_round_trip_verbatim() {}\n")
        findings, _, _ = self.repo.run()
        skipped = of(findings, "skipped-ref")
        self.assertEqual([f.severity for f in skipped], ["error"])

    def test_ignore_already_on_base_is_a_warning(self) -> None:
        self.repo.write(self.BRIDGE, "#[test]\n#[ignore]\nfn should_deliver_wrapper_round_trip_verbatim() {}\n")
        self.repo.commit_all("ignored on base")
        self.repo.write(self.BRIDGE, self.repo.read(self.BRIDGE) + "// touched\n")
        skipped = of(self.repo.run()[0], "skipped-ref")
        self.assertEqual([f.severity for f in skipped], ["warning"])

    def test_summary_drift_is_an_error_only_when_the_catalog_changed(self) -> None:
        drifted = self.repo.read(refresh.CATALOG).replace("total_tests: 2", "total_tests: 7")
        self.repo.write(refresh.CATALOG, drifted)
        self.repo.commit_all("drift on base")
        self.repo.write(self.BRIDGE, self.repo.read(self.BRIDGE) + "// unrelated change\n")
        drift = of(self.repo.run()[0], "summary-drift")
        self.assertEqual([f.severity for f in drift], ["warning"])
        self.repo.write(refresh.CATALOG, drifted + "# touched\n")
        drift = of(self.repo.run()[0], "summary-drift")
        self.assertEqual([f.severity for f in drift], ["error"])

    def test_apply_rewrites_only_the_ud_tests_item_of_that_row(self) -> None:
        ref = f"{self.BRIDGE}#should_deliver_wrapper_round_trip_verbatim"
        self.repo.write(
            refresh.CATALOG,
            self.repo.read(refresh.CATALOG).replace(
                "  - test_name: dropsOldMessages\n    ud_tests: []\n",
                f"  - test_name: dropsOldMessages\n    ud_tests: []\n    gaps:\n    - 'See {ref} for context.'\n",
            ),
        )
        self.repo.commit_all("gap mentions the ref")
        self.repo.git("mv", self.BRIDGE, "jdbc_bridge/src/logger_layer.rs")
        self.repo.run(apply=True)
        text = self.repo.read(refresh.CATALOG)
        self.assertIn("    - jdbc_bridge/src/logger_layer.rs#should_deliver", text)
        self.assertIn(f"'See {ref} for context.'", text)


class BaseResolution(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = TempRepo()
        self.addCleanup(self.repo.cleanup)
        self.repo.write("a.txt", "1\n")
        self.repo.commit_all("c1")
        self.c1 = self.repo.git("rev-parse", "HEAD").strip()
        self.repo.write("a.txt", "2\n")
        self.repo.commit_all("c2")
        self.c2 = self.repo.git("rev-parse", "HEAD").strip()
        self.repo.git("switch", "-q", "-c", "feature")
        self.repo.write("a.txt", "3\n")
        self.repo.commit_all("feature work")

    def resolve(self, explicit=None) -> str:
        return refresh.Repo(self.repo.root).resolve_base(explicit)

    def test_stale_ref_does_not_beat_a_fresh_one(self) -> None:
        # origin/main is stale (c1); eng/main is current (c2).
        self.repo.git("update-ref", "refs/remotes/origin/main", self.c1)
        self.repo.git("update-ref", "refs/remotes/eng/main", self.c2)
        self.assertEqual(self.resolve(), self.c2)

    def test_origin_main_wins_a_tie(self) -> None:
        self.repo.git("update-ref", "refs/remotes/origin/main", self.c2)
        self.repo.git("update-ref", "refs/remotes/eng/main", self.c2)
        self.assertEqual(self.resolve(), self.c2)

    def test_explicit_base_is_used_as_given(self) -> None:
        self.repo.git("update-ref", "refs/remotes/origin/main", self.c2)
        self.assertEqual(self.resolve(self.c1), self.c1)
        with self.assertRaises(refresh.GitError):
            self.resolve("no-such-rev")


class OldDriverLookup(unittest.TestCase):
    def test_locate_finds_method_line(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            test_dir = root / "src" / "test" / "java" / "net" / "snowflake"
            test_dir.mkdir(parents=True)
            (test_dir / "ConnectionIT.java").write_text(
                "class ConnectionIT {\n  @Test\n  public void shouldSetSessionParameter() {}\n}\n"
            )
            entry = refresh.Entry("api.connection.ConnectionIT.java", "shouldSetSessionParameter", 1, {})
            located = refresh.OldDriver(root).locate(entry)
            self.assertEqual(located, "src/test/java/net/snowflake/ConnectionIT.java:3")
        self.assertIsNone(refresh.OldDriver(None).locate(entry))


if __name__ == "__main__":
    unittest.main()
