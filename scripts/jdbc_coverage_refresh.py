#!/usr/bin/env python3
"""Refresh the JDBC old-driver coverage mapping for the current pull request.

``tests/oldTestsCoverage/jdbc.yaml`` maps every old snowflake-jdbc test to the
Universal Driver (UD) tests that make the same assertions. Nothing in CI reads it,
so a PR that renames a test, skips one, adds the API an old test needed, or adds a
test that closes an old one leaves the map stale. This is an on-demand tool, not a
gate: run it (or ``/jdbc-coverage-refresh``) when you change tests or the catalog
and want to know what the catalog now owes. Nothing runs it automatically.

It compares the working tree (committed, staged, unstaged and untracked changes)
with the merge base of ``--base`` and ``HEAD``, and reports what the PR owes the
catalog. It reports only what the PR touches, unless ``--all`` asks for a full
audit.

Findings:
  summary-drift     ``summary.total_tests`` / ``total_test_files`` differ from the
                    rows. ``--apply`` fixes them. Error when this PR touches the
                    catalog, else warning.
  dangling-ref      A ``ud_tests`` entry names a file or method that no longer
                    exists. Error when this PR broke it. ``--apply`` follows a file
                    rename; a renamed or deleted method needs a decision.
  skipped-ref       A ``ud_tests`` entry points at a test that is ``@Disabled``,
                    ``@SkipNewDriver`` or ``#[ignore]``. A skipped test is not
                    coverage. Error when this PR added the skip, else warning.
  gap-resolved      A row says ``Missing implementation: Class.method(...)`` and
                    this PR adds that method to UD. The row needs a test and a new
                    status.
  unmapped-candidate
                    A UD test method this PR adds looks like an unmapped or partial
                    old test (name similarity). A hint only: map it when the
                    assertions match, not when the names do. With ``--old-driver``
                    the old test's source location is included.
  status-hygiene    A row this PR changes has ``mapped`` with no ``ud_tests``,
                    ``partial`` with no ``gaps``, or no status at all.
  row-removed       A row present on the base is gone.

The report ends with the coverage delta (mapped / partial / not-applicable /
unmapped) between the base and the working tree, for the PR description.

Edits are surgical text replacements, never a YAML re-dump, so the diff stays small
and concurrent catalog PRs rebase cleanly. Only ``--apply`` edits anything.

Exit status: 0 normally. With ``--check``, 1 when any finding has severity
``error`` (for a script you wire up yourself). 2 on a usage or git error.

Examples:
    python3 scripts/jdbc_coverage_refresh.py
    python3 scripts/jdbc_coverage_refresh.py --apply
    python3 scripts/jdbc_coverage_refresh.py --old-driver /path/to/snowflake-jdbc
    python3 scripts/jdbc_coverage_refresh.py --check --json
"""

from __future__ import annotations

import argparse
import difflib
import json
import os
import re
import subprocess
import sys
from collections import Counter
from dataclasses import asdict, dataclass, field
from pathlib import Path, PurePosixPath
from typing import Callable

import yaml

REPO_ROOT = Path(__file__).resolve().parents[1]

CATALOG = "tests/oldTestsCoverage/jdbc.yaml"
DEFAULT_BASES = ("origin/main", "eng/main", "main")
PATHSPECS = ("jdbc", "jdbc_bridge", "sf_core", "tests/oldTestsCoverage")
RUST_TEST_ROOTS = ("sf_core/", "jdbc_bridge/")
STATUSES = ("mapped", "partial", "not-applicable", "unmapped")
CANDIDATE_THRESHOLD = 0.5
MAX_CANDIDATES = 3

RUST_TEST_ATTR = re.compile(r"#\[(?:\w+::)?(?:test|rstest)\b")
RUST_FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)")
TEST_ANNOTATIONS = re.compile(r"@(Test|ParameterizedTest|TestTemplate|RepeatedTest|TestFactory)\b")
SKIP_ANNOTATIONS = re.compile(r"@Disabled\b|@SkipNewDriver\b")
GAP_API_RE = re.compile(r"Missing implementation:\s*`?([A-Z]\w*)\.(\w+)\(")
STOPWORDS = frozenset(
    "test tests should it when with the a an and to of for on in is are returns return "
    "does do not no uses use via from by as at if then".split()
)

SEVERITIES = ("error", "warning", "note")


@dataclass
class Finding:
    kind: str
    severity: str
    message: str
    path: str | None = None
    line: int | None = None
    suggestion: str | None = None
    detail: dict = field(default_factory=dict)

    def location(self) -> str:
        if self.path is None:
            return ""
        return self.path if self.line is None else f"{self.path}:{self.line}"


class GitError(RuntimeError):
    pass


class Repo:
    def __init__(self, root: Path) -> None:
        self.root = root

    def git(self, *args: str, check: bool = True) -> str:
        proc = subprocess.run(
            ["git", *args],
            cwd=self.root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if check and proc.returncode != 0:
            raise GitError(f"git {' '.join(args)} failed: {proc.stderr.strip()}")
        return proc.stdout if proc.returncode == 0 else ""

    def rev_exists(self, rev: str) -> bool:
        return (
            subprocess.run(
                ["git", "rev-parse", "--verify", "--quiet", f"{rev}^{{commit}}"],
                cwd=self.root,
                capture_output=True,
            ).returncode
            == 0
        )

    def resolve_base(self, explicit: str | None) -> str:
        named = explicit or os.environ.get("JDBC_COVERAGE_BASE", "").strip()
        if named:
            # A revision the user named is used as given, never second-guessed.
            if not self.rev_exists(named):
                raise GitError(f"{named} does not exist; pass a valid --base")
            return self.git("merge-base", named, "HEAD").strip()
        # No named base: use the default ref whose merge base is closest to HEAD, so a
        # stale local ref (an old eng/main or main) cannot supply an old merge base.
        # Ties go to the earlier entry in DEFAULT_BASES.
        best: tuple[int, str] | None = None
        for rev in DEFAULT_BASES:
            if not self.rev_exists(rev):
                continue
            merge_base = self.git("merge-base", rev, "HEAD", check=False).strip()
            if not merge_base:
                continue
            ahead = int(self.git("rev-list", "--count", f"{merge_base}..HEAD").strip() or 0)
            if best is None or ahead < best[0]:
                best = (ahead, merge_base)
        if best is None:
            raise GitError(f"none of {', '.join(DEFAULT_BASES)} exists; pass --base")
        return best[1]

    def read_base(self, base: str, path: str) -> str | None:
        proc = subprocess.run(
            ["git", "show", f"{base}:{path}"], cwd=self.root, capture_output=True
        )
        if proc.returncode != 0:
            return None
        return proc.stdout.decode("utf-8", errors="replace")

    def read_work(self, path: str) -> str | None:
        file = self.root / path
        if not file.is_file():
            return None
        try:
            return file.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            return None


@dataclass
class Change:
    base: str
    status: dict[str, str] = field(default_factory=dict)  # path -> A | M | D | R
    renamed: dict[str, str] = field(default_factory=dict)  # old path -> new path

    def touched(self, path: str) -> bool:
        return path in self.status


def collect_change(repo: Repo, base: str) -> Change:
    change = Change(base=base)
    out = repo.git("diff", "--name-status", "-M", base, "--", *PATHSPECS)
    for row in out.splitlines():
        parts = row.split("\t")
        code = parts[0][:1]
        if code == "R" and len(parts) == 3:
            change.renamed[parts[1]] = parts[2]
            change.status[parts[1]] = "D"
            change.status[parts[2]] = "R"
        elif len(parts) >= 2:
            change.status[parts[1]] = code
    for path in repo.git("ls-files", "--others", "--exclude-standard", "--", *PATHSPECS).splitlines():
        if path:
            change.status.setdefault(path, "A")
    return change


# ---------------------------------------------------------------- catalog


@dataclass
class Entry:
    file: str  # catalog key
    name: str
    line: int
    data: dict
    end_line: int | None = None  # 1-based last line of the row

    @property
    def ud_tests(self) -> list[str]:
        refs = self.data.get("ud_tests") or []
        return [r if isinstance(r, str) else str(r.get("path", "")) for r in refs]

    @property
    def gaps(self) -> list[str]:
        return [str(g) for g in (self.data.get("gaps") or [])]

    @property
    def status(self) -> str:
        status = self.data.get("status")
        if status in STATUSES:
            return status
        return "unmapped" if not self.ud_tests else "mapped"

    def key(self) -> tuple[str, str]:
        return (self.file, self.name)

    def fingerprint(self) -> str:
        return json.dumps(self.data, sort_keys=True, default=str)


def parse_catalog(text: str) -> tuple[dict, list[Entry]]:
    """Return the parsed document and its rows with 1-based line numbers."""
    data = yaml.safe_load(text) or {}
    root = yaml.compose(text, Loader=yaml.SafeLoader)
    entries: list[Entry] = []
    tests = data.get("tests") or {}
    tests_node = None
    if isinstance(root, yaml.MappingNode):
        for key_node, value_node in root.value:
            if getattr(key_node, "value", None) == "tests":
                tests_node = value_node
    if not isinstance(tests, dict) or tests_node is None:
        return data, entries
    for (file_key, rows), (_, rows_node) in zip(tests.items(), tests_node.value):
        for row, row_node in zip(rows or [], getattr(rows_node, "value", []) or []):
            if isinstance(row, dict):
                entries.append(
                    Entry(
                        str(file_key),
                        str(row.get("test_name", "")),
                        row_node.start_mark.line + 1,
                        row,
                        end_line=row_node.end_mark.line + (1 if row_node.end_mark.column else 0),
                    )
                )
    return data, entries


def status_counts(entries: list[Entry]) -> dict[str, int]:
    counts = {status: 0 for status in STATUSES}
    for entry in entries:
        counts[entry.status] += 1
    return counts


# ---------------------------------------------------------------- source scanning

_JAVA_DECL_TEMPLATE = (
    r"^[ \t]*(?:(?:public|protected|private|static|final|synchronized|abstract|default)\s+)*"
    r"(?:<[^>]+>\s*)?[\w<>\[\],.? ]+\s+{name}\s*\("
)
_JAVA_ANY_DECL = re.compile(
    r"^[ \t]*(?:(?:public|protected|private|static|final|synchronized|abstract|default)\s+)*"
    r"(?:<[^>]+>\s*)?[\w<>\[\],.? ]+\s+(\w+)\s*\("
)
_JAVA_CLASS_RE = re.compile(r"^[ \t]*(?:(?:public|final|abstract)\s+)*(?:class|interface|enum)\s+\w+")


def method_name(ref_method: str) -> str:
    return re.split(r"[(\[<]", ref_method, maxsplit=1)[0].strip()


def find_decl(text: str, path: str, method: str) -> int | None:
    """0-based line of the method declaration, or None."""
    lines = text.splitlines()
    if path.endswith(".rs"):
        pattern = re.compile(rf"\bfn\s+{re.escape(method)}\b")
    elif path.endswith(".java"):
        pattern = re.compile(_JAVA_DECL_TEMPLATE.format(name=re.escape(method)))
    else:
        pattern = re.compile(rf"\b{re.escape(method)}\b")
    for index, line in enumerate(lines):
        if path.endswith(".java") and line.lstrip().startswith(("return ", "new ", "throw ")):
            continue
        if pattern.search(line):
            return index
    return None


def leading_block(lines: list[str], index: int) -> str:
    """Annotation and comment lines directly above ``lines[index]``."""
    block: list[str] = []
    j = index - 1
    while j >= 0:
        stripped = lines[j].strip()
        if not stripped or stripped.endswith(";") or stripped.endswith("}"):
            break
        block.append(stripped)
        j -= 1
    return "\n".join(reversed(block))


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" \t"))


def skip_reason(text: str, path: str, method: str) -> str | None:
    lines = text.splitlines()
    decl = find_decl(text, path, method)
    if decl is None:
        return None
    if path.endswith(".rs"):
        found = re.search(r"#\[ignore\b[^\]]*\]", leading_block(lines, decl))
        return found.group(0) if found else None
    if not path.endswith(".java"):
        return None
    found = SKIP_ANNOTATIONS.search(leading_block(lines, decl))
    if found:
        return found.group(0)
    # Class-level skips apply to the types that contain the method, not to any class in
    # the file: walk back from the declaration, taking each preceding type declaration
    # that is indented less than what we have reached so far (its enclosing type).
    reached = _indent(lines[decl])
    for index in range(decl - 1, -1, -1):
        if _JAVA_CLASS_RE.match(lines[index]) and _indent(lines[index]) < reached:
            found = SKIP_ANNOTATIONS.search(leading_block(lines, index))
            if found:
                return found.group(0)
            reached = _indent(lines[index])
            if reached == 0:
                break
    return None


def java_test_methods(text: str) -> dict[str, int]:
    """``{method name: 1-based line}`` for JUnit test methods (heuristic scan)."""
    methods: dict[str, int] = {}
    pending_test = False
    for number, line in enumerate(text.splitlines(), start=1):
        stripped = line.strip()
        if stripped.startswith("@"):
            if TEST_ANNOTATIONS.match(stripped):
                pending_test = True
            continue
        decl = _JAVA_ANY_DECL.match(line)
        if decl and pending_test and not stripped.startswith(("return", "new ", "throw")):
            methods.setdefault(decl.group(1), number)
            pending_test = False
        elif decl or _JAVA_CLASS_RE.match(line) or stripped.endswith((";", "}")):
            pending_test = False
    return methods


def rust_test_methods(text: str) -> dict[str, int]:
    """``{fn name: 1-based line}`` for ``#[test]``-style functions (heuristic scan)."""
    methods: dict[str, int] = {}
    pending_test = False
    for number, line in enumerate(text.splitlines(), start=1):
        stripped = line.strip()
        if stripped.startswith("#["):
            if RUST_TEST_ATTR.match(stripped):
                pending_test = True
            continue
        if not stripped or stripped.startswith("//"):
            continue
        decl = RUST_FN_RE.match(line)
        if decl and pending_test:
            methods.setdefault(decl.group(1), number)
        pending_test = False
    return methods


# ---------------------------------------------------------------- refs


def split_ref(ref: str) -> tuple[str, str | None]:
    path, _, method = ref.partition("#")
    return path.strip(), (method_name(method) if method else None)


def resolve_ref(ref: str, read: Callable[[str], str | None]) -> str:
    """``ok`` | ``file-missing`` | ``method-missing``."""
    path, method = split_ref(ref)
    text = read(path)
    if text is None:
        return "file-missing"
    if method and find_decl(text, path, method) is None:
        return "method-missing"
    return "ok"


# ---------------------------------------------------------------- similarity


def tokens(name: str) -> set[str]:
    spaced = re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", name)
    words = re.split(r"[^A-Za-z0-9]+", spaced)
    return {w.lower() for w in words if w and w.lower() not in STOPWORDS}


def class_of_key(key: str) -> str:
    parts = key.split(".")
    return parts[-2] if len(parts) >= 2 else parts[0]


def class_tokens(name: str) -> set[str]:
    return tokens(re.sub(r"(Tests?|IT)$", "", name))


def similarity(ud_class: str, ud_method: str, entry: Entry) -> float:
    a, b = tokens(ud_method), tokens(entry.name)
    if not a or not b:
        return 0.0
    score = len(a & b) / len(a | b)
    if class_tokens(ud_class) & class_tokens(class_of_key(entry.file)):
        score += 0.15
    return score


# ---------------------------------------------------------------- old driver


class OldDriver:
    """Locates old test source by class and method in a snowflake-jdbc checkout."""

    def __init__(self, root: Path | None) -> None:
        self.index: dict[str, list[Path]] = {}
        self.root = root
        if root and (root / "src" / "test" / "java").is_dir():
            for file in (root / "src" / "test" / "java").rglob("*.java"):
                self.index.setdefault(file.stem, []).append(file)
        else:
            self.root = None

    def locate(self, entry: Entry) -> str | None:
        if self.root is None:
            return None
        cls = class_of_key(entry.file)
        for file in sorted(self.index.get(cls, [])):
            text = file.read_text(encoding="utf-8", errors="replace")
            decl = find_decl(text, file.name, method_name(entry.name))
            if decl is not None:
                return f"{file.relative_to(self.root).as_posix()}:{decl + 1}"
        return None


# ---------------------------------------------------------------- analysis


def main_java_index(repo: Repo) -> dict[str, list[str]]:
    index: dict[str, list[str]] = {}
    root = repo.root / "jdbc" / "src" / "main" / "java"
    if root.is_dir():
        for file in root.rglob("*.java"):
            index.setdefault(file.stem, []).append(file.relative_to(repo.root).as_posix())
    return index


def declares_method(text: str | None, method: str) -> bool:
    return text is not None and find_decl(text, "x.java", method) is not None


def analyse(
    repo: Repo,
    change: Change,
    *,
    apply: bool,
    audit_all: bool,
    old_driver: OldDriver,
) -> tuple[list[Finding], list[str], dict]:
    findings: list[Finding] = []
    applied: list[str] = []

    text_now = repo.read_work(CATALOG)
    if text_now is None:
        raise GitError(f"{CATALOG} not found")
    data_now, entries_now = parse_catalog(text_now)
    text_base = repo.read_base(change.base, CATALOG)
    entries_base: list[Entry] = parse_catalog(text_base)[1] if text_base else []

    base_by_key: dict[tuple[str, str], list[str]] = {}
    for entry in entries_base:
        base_by_key.setdefault(entry.key(), []).append(entry.fingerprint())
    changed: list[Entry] = []
    for entry in entries_now:
        known = base_by_key.get(entry.key(), [])
        if entry.fingerprint() not in known:
            changed.append(entry)
    changed_ids = {id(e) for e in changed}
    now_keys = {e.key() for e in entries_now}

    read_now = repo.read_work
    read_base: Callable[[str], str | None] = lambda p: repo.read_base(change.base, p)  # noqa: E731

    # 1. summary totals
    summary = data_now.get("summary") or {}
    actual_tests = len(entries_now)
    actual_files = len({e.file for e in entries_now})
    drift = {
        "total_tests": (summary.get("total_tests"), actual_tests),
        "total_test_files": (summary.get("total_test_files"), actual_files),
    }
    drifted = {k: v for k, v in drift.items() if v[0] != v[1]}
    if drifted:
        detail = ", ".join(f"{k}: {old} -> {new}" for k, (old, new) in drifted.items())
        if apply:
            new_text = text_now
            for field_name, (_, new) in drifted.items():
                new_text = re.sub(
                    rf"(?m)^(\s+{field_name}:\s*)\d+", rf"\g<1>{new}", new_text, count=1
                )
            (repo.root / CATALOG).write_text(new_text, encoding="utf-8")
            text_now = new_text
            applied.append(f"summary totals ({detail})")
        else:
            findings.append(
                Finding(
                    "summary-drift",
                    "error" if change.touched(CATALOG) else "warning",
                    f"summary does not match the rows ({detail}).",
                    path=CATALOG,
                    suggestion="Run with --apply to reconcile the totals.",
                )
            )

    # 2. dangling and skipped refs
    renames = change.renamed
    refs: list[tuple[Entry, str]] = [(e, ref) for e in entries_now for ref in e.ud_tests]
    skipped_seen: set[tuple[str, str, str]] = set()
    rewrites: list[tuple[Entry, str, str]] = []
    for entry, ref in refs:
        path, method = split_ref(ref)
        relevant = audit_all or id(entry) in changed_ids or change.touched(path)
        if not relevant:
            continue
        state = resolve_ref(ref, read_now)
        if state != "ok":
            broke = resolve_ref(ref, read_base) == "ok"
            new_path = renames.get(path)
            suggestion = None
            if new_path and resolve_ref(ref.replace(path, new_path, 1), read_now) == "ok":
                if apply:
                    rewrites.append((entry, ref, ref.replace(path, new_path, 1)))
                    continue
                suggestion = f"The file moved to {new_path}; --apply rewrites the reference."
            elif state == "method-missing":
                suggestion = rename_hint(repo, change, path, method)
            else:
                suggestion = (
                    "The test file is gone. Map a replacement test, or set ud_tests: [] and "
                    "downgrade status (and keep a gap)."
                )
            findings.append(
                Finding(
                    "dangling-ref",
                    "error" if broke else "warning",
                    f"{entry.name} -> {ref}: {state.replace('-', ' ')}"
                    + (" (this change broke it)." if broke else " (already broken on the base)."),
                    path=CATALOG,
                    line=entry.line,
                    suggestion=suggestion,
                    detail={"old_test": entry.name, "catalog_key": entry.file, "ref": ref},
                )
            )
            continue
        if method is None:
            continue
        text = read_now(path)
        reason = skip_reason(text or "", path, method)
        if reason and (entry.file, entry.name, ref) not in skipped_seen:
            skipped_seen.add((entry.file, entry.name, ref))
            base_text_for_ref = read_base(path)
            introduced = (
                base_text_for_ref is not None
                and find_decl(base_text_for_ref, path, method) is not None
                and skip_reason(base_text_for_ref, path, method) is None
            )
            findings.append(
                Finding(
                    "skipped-ref",
                    "error" if introduced else "warning",
                    f"{entry.name} -> {ref} is {reason}; a skipped test is not coverage"
                    + (" (this change added the skip)." if introduced else "."),
                    path=CATALOG,
                    line=entry.line,
                    suggestion="Remove the reference, or fix the test and drop the skip. "
                    "Downgrade the row if no other test covers it.",
                    detail={"old_test": entry.name, "catalog_key": entry.file, "ref": ref},
                )
            )
    if rewrites:
        new_text = text_now
        done: list[str] = []
        for entry, old_ref, new_ref in rewrites:
            new_text, replaced = rewrite_ref(new_text, entry, old_ref, new_ref)
            if replaced:
                done.append(f"rewrote {old_ref} -> {new_ref}")
        if new_text != text_now:
            (repo.root / CATALOG).write_text(new_text, encoding="utf-8")
            text_now = new_text
        applied.extend(sorted(set(done)))

    # 3. gaps closed by this PR
    main_index = main_java_index(repo)
    for entry in entries_now:
        if entry.status == "mapped":
            continue
        for gap in entry.gaps:
            match = GAP_API_RE.search(gap)
            if not match:
                continue
            cls, method = match.groups()
            explicit = re.search(r"(jdbc/src/main/java/\S+?\.java)", gap)
            candidates = [explicit.group(1)] if explicit else main_index.get(cls, [])
            for path in candidates:
                if not change.touched(path):
                    continue
                if declares_method(read_now(path), method) and not declares_method(
                    read_base(path), method
                ):
                    findings.append(
                        Finding(
                            "gap-resolved",
                            "warning",
                            f"{entry.name}: this change adds {cls}.{method}(...) to UD ({path}); "
                            "the 'Missing implementation' gap is stale.",
                            path=CATALOG,
                            line=entry.line,
                            suggestion="Check the body is not a stub. Map a test with the same "
                            "assertions as the old test, then update status and gaps.",
                            detail={"old_test": entry.name, "catalog_key": entry.file, "ud": path},
                        )
                    )
                    break

    # 4. new UD tests that look like unmapped old tests
    mapped_refs = {split_ref(ref)[:2] for _, ref in refs}
    open_entries = [e for e in entries_now if e.status in ("unmapped", "partial")]
    new_tests = added_test_methods(repo, change)
    for path, methods in sorted(new_tests.items()):
        cls = PurePosixPath(path).stem
        for method, line in sorted(methods.items(), key=lambda kv: kv[1]):
            if (path, method) in mapped_refs:
                continue
            scored = sorted(
                ((similarity(cls, method, e), e) for e in open_entries),
                key=lambda pair: -pair[0],
            )
            top = [(s, e) for s, e in scored[:MAX_CANDIDATES] if s >= CANDIDATE_THRESHOLD]
            if not top:
                continue
            findings.append(
                Finding(
                    "unmapped-candidate",
                    "note",
                    f"New UD test {cls}#{method} resembles {len(top)} open old test(s).",
                    path=path,
                    line=line,
                    suggestion="Compare assertions with each candidate; map only on a match.",
                    detail={
                        "ud_test": f"{path}#{method}",
                        "candidates": [
                            {
                                "score": round(score, 2),
                                "catalog_key": e.file,
                                "old_test": e.name,
                                "status": e.status,
                                "catalog_line": e.line,
                                "old_source": old_driver.locate(e),
                            }
                            for score, e in top
                        ],
                    },
                )
            )

    # 5. hygiene of rows this PR changes
    for entry in changed:
        raw_status = entry.data.get("status")
        if raw_status == "mapped" and not entry.ud_tests:
            findings.append(
                Finding(
                    "status-hygiene",
                    "error",
                    f"{entry.name} is 'mapped' but has no ud_tests.",
                    path=CATALOG,
                    line=entry.line,
                    suggestion="Add the covering test, or set the status to unmapped/partial.",
                )
            )
        elif raw_status == "partial" and not entry.gaps:
            findings.append(
                Finding(
                    "status-hygiene",
                    "warning",
                    f"{entry.name} is 'partial' but names no gap.",
                    path=CATALOG,
                    line=entry.line,
                    suggestion="State what the mapped tests do not assert.",
                )
            )
        elif raw_status is None:
            findings.append(
                Finding(
                    "status-hygiene",
                    "note",
                    f"{entry.name} has no explicit status.",
                    path=CATALOG,
                    line=entry.line,
                    suggestion="Set status to mapped, partial, not-applicable, or leave it "
                    "unmapped with a gap.",
                )
            )
    for key in sorted(set(base_by_key) - now_keys):
        findings.append(
            Finding(
                "row-removed",
                "warning",
                f"Row {key[1]} ({key[0]}) was removed from the catalog.",
                path=CATALOG,
                suggestion="Rows leave only when the old driver deletes the test.",
            )
        )

    delta = {
        "base": status_counts(entries_base),
        "now": status_counts(parse_catalog(text_now)[1]),
        "rows_base": len(entries_base),
        "rows_now": len(entries_now),
    }
    return findings, applied, delta


def rewrite_ref(text: str, entry: Entry, old_ref: str, new_ref: str) -> tuple[str, bool]:
    """Replace ``old_ref`` with ``new_ref`` on the ``ud_tests`` list item lines of one row.

    Only a line that is exactly ``- <old_ref>`` (optionally quoted) inside the row's own
    line range changes, so the same string in a gap or note is left alone.
    """
    lines = text.split("\n")
    start = entry.line - 1
    end = entry.end_line if entry.end_line else len(lines)
    item = re.compile(rf"^(\s*-\s+)([\"']?){re.escape(old_ref)}\2\s*$")
    replaced = False
    for index in range(start, min(end, len(lines))):
        match = item.match(lines[index])
        if match:
            lines[index] = f"{match.group(1)}{match.group(2)}{new_ref}{match.group(2)}"
            replaced = True
    return "\n".join(lines), replaced


def rename_hint(repo: Repo, change: Change, path: str, method: str | None) -> str:
    base_text = repo.read_base(change.base, path)
    now_text = repo.read_work(path)
    if now_text is None or method is None:
        return "Find the replacement test and update the reference."
    old_methods = set(java_test_methods(base_text or ""))
    added = [m for m in java_test_methods(now_text) if m not in old_methods]
    close = difflib.get_close_matches(method, added, n=1, cutoff=0.6)
    if close:
        return f"Probably renamed to {path}#{close[0]}; verify, then update the reference."
    return "The method was removed or renamed. Update the reference or downgrade the row."


def added_test_methods(repo: Repo, change: Change) -> dict[str, dict[str, int]]:
    result: dict[str, dict[str, int]] = {}
    reverse = {new: old for old, new in change.renamed.items()}
    for path, code in change.status.items():
        if code == "D":
            continue
        is_java = path.startswith("jdbc/src/test/") and path.endswith(".java")
        is_rust = path.startswith(RUST_TEST_ROOTS) and path.endswith(".rs")
        if not (is_java or is_rust):
            continue
        scan = java_test_methods if is_java else rust_test_methods
        now_text = repo.read_work(path)
        if now_text is None:
            continue
        base_text = repo.read_base(change.base, reverse.get(path, path)) or ""
        before = set(scan(base_text))
        fresh = {m: n for m, n in scan(now_text).items() if m not in before}
        if fresh:
            result[path] = fresh
    return result


# ---------------------------------------------------------------- output


def delta_lines(delta: dict) -> list[str]:
    base, now = delta["base"], delta["now"]
    out = [
        "Coverage vs the old driver (base -> working tree)",
        f"  rows: {delta['rows_base']} -> {delta['rows_now']}",
    ]
    for status in STATUSES:
        change = now[status] - base[status]
        sign = f"{change:+d}" if change else "0"
        out.append(f"  {status}: {base[status]} -> {now[status]} ({sign})")
    return out


def render_text(base: str, change: Change, findings: list[Finding], applied: list[str], delta: dict) -> str:
    out = ["JDBC old-driver coverage refresh", f"Base: {base[:12]} ... worktree", ""]
    out.extend(delta_lines(delta))
    out.append("")
    if applied:
        out.append(f"Applied ({len(applied)})")
        out.extend(f"  - {row}" for row in applied)
        out.append("")
    counts = Counter(f.severity for f in findings)
    out.append(
        f"Findings ({len(findings)}): {counts['error']} error, {counts['warning']} warning, "
        f"{counts['note']} note"
    )
    order = {sev: i for i, sev in enumerate(SEVERITIES)}
    for index, f in enumerate(sorted(findings, key=lambda x: (order[x.severity], x.kind)), start=1):
        out.append(f"{index}. [{f.severity}] {f.kind}")
        out.append(f"   {f.message}")
        if f.location():
            out.append(f"   at {f.location()}")
        for cand in f.detail.get("candidates", []):
            where = f" ({cand['old_source']})" if cand.get("old_source") else ""
            out.append(
                f"   - {cand['score']:.2f} {cand['catalog_key']} :: {cand['old_test']} "
                f"[{cand['status']}, catalog line {cand['catalog_line']}]{where}"
            )
        if f.suggestion:
            out.append(f"   next: {f.suggestion}")
    if not findings:
        out.append("Nothing to refresh.")
    return "\n".join(out)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Refresh the JDBC old-driver coverage mapping for the current change."
    )
    parser.add_argument(
        "--base",
        help="revision to compare with (default: $JDBC_COVERAGE_BASE, else the merge base "
        "of origin/main, eng/main or main that is closest to HEAD)",
    )
    parser.add_argument(
        "--apply", action="store_true", help="fix summary totals and follow file renames"
    )
    parser.add_argument(
        "--all", action="store_true", dest="audit_all", help="audit every row, not only the PR's"
    )
    parser.add_argument(
        "--old-driver",
        type=Path,
        default=Path(os.environ["OLD_JDBC_REPO"]) if os.environ.get("OLD_JDBC_REPO") else None,
        help="snowflake-jdbc checkout, to locate old test source (default: $OLD_JDBC_REPO)",
    )
    parser.add_argument("--check", action="store_true", help="exit 1 when any error remains")
    parser.add_argument("--json", action="store_true", help="print machine-readable output")
    parser.add_argument("--repo", type=Path, default=REPO_ROOT, help=argparse.SUPPRESS)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    repo = Repo(args.repo)
    try:
        base = repo.resolve_base(args.base)
        change = collect_change(repo, base)
        findings, applied, delta = analyse(
            repo,
            change,
            apply=args.apply,
            audit_all=args.audit_all,
            old_driver=OldDriver(args.old_driver.expanduser() if args.old_driver else None),
        )
    except GitError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    if args.json:
        print(
            json.dumps(
                {
                    "base": base,
                    "applied": applied,
                    "delta": delta,
                    "findings": [asdict(f) for f in findings],
                },
                indent=2,
            )
        )
    else:
        print(render_text(base, change, findings, applied, delta))

    if args.check and any(f.severity == "error" for f in findings):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
