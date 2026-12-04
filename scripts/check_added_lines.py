#!/usr/bin/env python3
"""Mechanical review rules, checked on the lines a change adds.

The comparison base is the merge base of ``--base`` (default
``$ADDED_LINES_BASE``, else ``origin/main``) and ``HEAD``. A shallow checkout has no merge base, so CI compares with
``--base`` itself; there the checkout already merges the pull request into it.
Lines that already exist on the base are not checked.

Rules:
  todo         TODO and FIXME cite a SNOW-N ticket.
  mock-domain  Test hosts use snowflake.com, not test.com or example.com.
  mirror-path  Public files do not name the Copybara-excluded directory.
  action-ref   A remote GitHub Action ref that nothing under .github/ used on
               the base is reported (a warning); with --pr-metadata the PR
               description has to acknowledge the snowflakedb allowlist.
  weak-tsfn    Every build_threadsafe_function() chain in nodejs_bridge/src
               states .weak::<true>() or .weak::<false>(). The whole file is
               checked, not only added lines.

With --pr-metadata the script checks the PR title, description, branch, and
commit messages (PR_TITLE, PR_BODY, PR_BRANCH, and the --commits JSON-lines
file) instead of files.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

EXCLUDED_DIR = "NO" + "MIRROR"


@dataclass(frozen=True)
class AddedLine:
    path: str
    number: int
    text: str


@dataclass(frozen=True)
class Finding:
    path: str
    line: int | None
    message: str
    warning: bool = False

    def __str__(self) -> str:
        where = self.path if self.line is None else f"{self.path}:{self.line}"
        return f"{'warning: ' if self.warning else ''}{where}: {self.message}"


@dataclass(frozen=True)
class Scope:
    """Folder and extension selection with the semantics of ``.ai/review`` rulesets.

    ``"."`` selects files at the repository root only.
    """

    folders: tuple[str, ...]
    excluded: tuple[str, ...] = ()
    extensions: frozenset[str] | None = None

    def contains(self, path: str) -> bool:
        if any(path == e or path.startswith(e + "/") for e in self.excluded):
            return False
        if self.extensions is not None and Path(path).suffix not in self.extensions:
            return False
        if "/" not in path:
            return "." in self.folders
        return any(path.startswith(f + "/") for f in self.folders if f != ".")


TODO_SCOPE = Scope(
    folders=(
        ".", "adr", "doc", "sf_core", "python", "nodejs", "odbc", "odbc_tests", "jdbc",
        "tests", "error_trace", "proto_utils", "proto_generator", "odbc_trace_tool",
        "jdbc_bridge",
    ),
    excluded=(
        EXCLUDED_DIR, ".ai", ".cursor", ".claude", ".buildkite", "nodejs/tests/_old-driver-reference",
    ),
)
MOCK_DOMAIN_SCOPE = Scope(
    folders=(
        "tests/definitions", "sf_core/tests", "jdbc/src/test", "odbc_tests", "python/tests",
        "nodejs/tests", "dotnet/tests", "gosnowflake",
    ),
    excluded=(
        "odbc_tests/build", "odbc_tests/cmake-build", "odbc_tests/cmake-build-reference",
        "python/tests/__pycache__", "nodejs/tests/_old-driver-reference", "nodejs/node_modules",
    ),
    extensions=frozenset(
        {".ts", ".js", ".py", ".java", ".rs", ".cpp", ".hpp", ".h", ".cs", ".go", ".feature"}
    ),
)
MIRROR_PATH_SCOPE = Scope(
    folders=(
        ".", "adr", "doc", "sf_core", "python", "nodejs", "odbc", "odbc_tests", "jdbc",
        "tests", "error_trace", "proto_utils", "proto_generator", "odbc_trace_tool",
        "jdbc_bridge",
    ),
    excluded=(
        EXCLUDED_DIR, ".ai", ".cursor", ".claude", ".buildkite", ".ci", ".github", "ci",
        "scripts", "tests/bugs_analysis", "tests/oldTestsCoverage", "tests/performance",
    ),
    extensions=frozenset(
        {".rs", ".java", ".py", ".js", ".ts", ".cpp", ".c", ".h", ".go", ".toml", ".md",
         ".mdc", ".rst", ".txt", ".yaml", ".yml", ".sh"}
    ),
)
ACTION_REF_SCOPE = Scope(folders=(".github",), extensions=frozenset({".yml", ".yaml"}))
WEAK_TSFN_SCOPE = Scope(folders=("nodejs_bridge/src",), extensions=frozenset({".rs"}))

_TODO_RE = re.compile(r"\b(TODO|FIXME)\b")
_TICKET_RE = re.compile(r"\bSNOW-\d+\b")
_BD_REF_RE = re.compile(r"\bBD#\d+")
_FENCE_RE = re.compile(r"^\s*(```|~~~)")
_MOCK_HOST_RE = re.compile(r"(?<![@\w.-])(?:[\w-]+\.)*(?:test|example)\.com\b")
_EXCLUDED_DIR_RE = re.compile(rf"(?<![A-Za-z0-9_]){EXCLUDED_DIR}(?![A-Za-z0-9_])")
_USES_RE = re.compile(r"^\s*(?:-\s+)?uses:\s*['\"]?(?P<ref>[^'\"\s#]+)")
_TSFN_RE = re.compile(r"\bbuild_threadsafe_function\b")
_WEAK_RE = re.compile(r"\.weak::<(?:true|false)>\(\)")
_ALLOWLIST_ACK_RE = re.compile(r"self-serve-snowflakedb|default_actions\.yml")
_HUNK_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(?P<start>\d+)(?:,\d+)? @@")


def _normalize(text: str) -> str:
    return " ".join(text.split())


def _git(root: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args], cwd=root, check=False, capture_output=True, text=True, encoding="utf-8",
        errors="replace",
    )


def resolve_base(root: Path, base: str) -> str:
    merge_base = _git(root, "merge-base", base, "HEAD")
    if merge_base.returncode == 0 and merge_base.stdout.strip():
        return merge_base.stdout.strip()
    verified = _git(root, "rev-parse", "--verify", f"{base}^{{commit}}")
    if verified.returncode != 0:
        raise RuntimeError(f"unknown git revision {base!r}")
    return verified.stdout.strip()


def parse_unified_diff(text: str) -> tuple[list[AddedLine], list[str]]:
    """Return the added lines with their new line numbers, and the removed lines' text."""
    added: list[AddedLine] = []
    removed: list[str] = []
    path: str | None = None
    number = 0
    in_header = False
    for line in text.splitlines():
        if line.startswith("diff --git "):
            in_header = True
        elif in_header and line.startswith("+++ "):
            target = line[4:]
            path = target[2:] if target.startswith("b/") else None
        elif in_header and not line.startswith("@@"):
            continue
        elif (hunk := _HUNK_RE.match(line)) is not None:
            in_header = False
            number = int(hunk.group("start"))
        elif line.startswith("+"):
            if path is not None:
                added.append(AddedLine(path, number, line[1:]))
            number += 1
        elif line.startswith("-"):
            removed.append(line[1:])
        elif line.startswith(" "):
            number += 1
    return added, removed


def collect_changes(root: Path, base: str) -> tuple[list[AddedLine], set[str]]:
    diff = _git(root, "diff", "-U0", "--no-color", "--no-ext-diff", "--find-renames", base)
    if diff.returncode != 0:
        raise RuntimeError(f"git diff {base} failed: {diff.stderr.strip()}")
    added, removed = parse_unified_diff(diff.stdout)
    untracked = _git(root, "ls-files", "--others", "--exclude-standard")
    for rel in untracked.stdout.splitlines():
        try:
            text = (root / rel).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        added.extend(AddedLine(rel, n, line) for n, line in enumerate(text.splitlines(), 1))
    return added, {_normalize(line) for line in removed if line.strip()}


def _fenced_lines(text: str) -> set[int]:
    inside = False
    fenced: set[int] = set()
    for number, line in enumerate(text.splitlines(), 1):
        if _FENCE_RE.match(line):
            inside = not inside
            fenced.add(number)
        elif inside:
            fenced.add(number)
    return fenced


def check_todo(lines: list[AddedLine], removed: set[str], root: Path) -> list[Finding]:
    findings: list[Finding] = []
    fences: dict[str, set[int]] = {}
    for line in lines:
        if not TODO_SCOPE.contains(line.path) or not _TODO_RE.search(line.text):
            continue
        if _TICKET_RE.search(line.text) or _BD_REF_RE.search(line.text):
            continue
        if _normalize(line.text) in removed:
            continue
        if line.path.endswith((".md", ".mdc")):
            if line.path not in fences:
                path = root / line.path
                fences[line.path] = _fenced_lines(path.read_text(encoding="utf-8")) if path.is_file() else set()
            if line.number in fences[line.path]:
                continue
        findings.append(
            Finding(line.path, line.number, "TODO/FIXME must cite a Jira ticket, e.g. TODO(SNOW-123456)")
        )
    return findings


def check_mock_domain(lines: list[AddedLine]) -> list[Finding]:
    findings: list[Finding] = []
    for line in lines:
        if not MOCK_DOMAIN_SCOPE.contains(line.path):
            continue
        for match in _MOCK_HOST_RE.finditer(line.text):
            findings.append(
                Finding(
                    line.path,
                    line.number,
                    f"{match.group()} in a test; mock and intercepted URLs use a snowflake.com host",
                )
            )
    return findings


_MIRROR_PATH_MESSAGE = (
    "names the Copybara-excluded internal directory; refer to "
    "ci/mirroring/copy.bara.sky (EXCLUDED_PATHS) or say 'Copybara-excluded path'"
)


def check_mirror_path(lines: list[AddedLine]) -> list[Finding]:
    return [
        Finding(line.path, line.number, _MIRROR_PATH_MESSAGE)
        for line in lines
        if MIRROR_PATH_SCOPE.contains(line.path)
        and EXCLUDED_DIR not in line.path.split("/")[:-1]
        and _EXCLUDED_DIR_RE.search(line.text)
    ]


def _uses_ref(text: str) -> str | None:
    match = _USES_RE.match(text)
    if match is None or match.group("ref").startswith(("./", "docker://")):
        return None
    return match.group("ref")


def base_action_refs(root: Path, base: str) -> set[str]:
    grep = _git(root, "grep", "-h", "-F", "uses:", base, "--", ".github")
    return {ref for line in grep.stdout.splitlines() if (ref := _uses_ref(line))}


def new_action_refs(lines: list[AddedLine], known: set[str]) -> list[tuple[AddedLine, str]]:
    """Remote ``uses:`` refs on added lines that no workflow or action used on the base."""
    return [
        (line, ref)
        for line in lines
        if ACTION_REF_SCOPE.contains(line.path)
        and (ref := _uses_ref(line.text)) is not None
        and ref not in known
    ]


def check_action_refs(lines: list[AddedLine], known: set[str]) -> list[Finding]:
    first: dict[str, AddedLine] = {}
    for line, ref in new_action_refs(lines, known):
        first.setdefault(ref, line)
    return [
        Finding(
            line.path,
            line.number,
            f"{ref} is new to this repository; snowflakedb CI runs it only once it is on the "
            "org allowlist, and CI requires the PR description to say so",
            warning=True,
        )
        for ref, line in first.items()
    ]


def check_weak_tsfn(path: str, text: str) -> list[Finding]:
    findings: list[Finding] = []
    for match in _TSFN_RE.finditer(text):
        end = text.find(".build()", match.end())
        chain = text[match.end() : end] if end != -1 else text[match.end() :]
        if not _WEAK_RE.search(chain):
            findings.append(
                Finding(
                    path,
                    text.count("\n", 0, match.start()) + 1,
                    "build_threadsafe_function() must set .weak::<true>() before .build(); "
                    "a strong function keeps the Node.js process alive. Use .weak::<false>() "
                    "only with a process-exit-scenario.cjs entry",
                )
            )
    return findings


def check_files(root: Path, base: str, paths: list[str]) -> list[Finding]:
    resolved = resolve_base(root, base)
    added, removed = collect_changes(root, resolved)
    if paths:
        wanted = set(paths)
        added = [line for line in added if line.path in wanted]
    findings = (
        check_todo(added, removed, root)
        + check_mock_domain(added)
        + check_mirror_path(added)
        + check_action_refs(added, base_action_refs(root, resolved))
    )
    for rel in sorted({line.path for line in added} | set(paths)):
        path = root / rel
        if WEAK_TSFN_SCOPE.contains(rel) and path.is_file():
            findings += check_weak_tsfn(rel, path.read_text(encoding="utf-8"))
    return findings


def check_pr_metadata(
    *, title: str, body: str, branch: str, commits: list[dict], action_refs: list[str]
) -> list[Finding]:
    findings: list[Finding] = []
    surfaces = [("PR title", title), ("PR description", body), ("branch name", branch)]
    surfaces += [(f"commit {c.get('sha', '')[:9]}", c.get("message", "")) for c in commits]
    for label, text in surfaces:
        if _EXCLUDED_DIR_RE.search(text):
            findings.append(Finding(label, None, _MIRROR_PATH_MESSAGE))
    if action_refs and not _ALLOWLIST_ACK_RE.search(body):
        findings.append(
            Finding(
                "PR description",
                None,
                f"this PR changes GitHub Action refs ({', '.join(sorted(set(action_refs)))}). "
                "snowflakedb CI runs only allowlisted refs: link the update to "
                "configs/snowflakedb/default/default_actions.yml in snowflakedb/self-serve-snowflakedb, "
                "or state that the refs are already on default_actions.yml",
            )
        )
    return findings


def _read_commits(path: Path | None) -> list[dict]:
    if path is None:
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="*", help="limit file checks to these paths (default: every changed file)")
    parser.add_argument("--base", default=os.environ.get("ADDED_LINES_BASE") or "origin/main")
    parser.add_argument("--root", type=Path, default=Path("."))
    parser.add_argument("--pr-metadata", action="store_true", help="check PR_TITLE, PR_BODY, PR_BRANCH, and --commits")
    parser.add_argument("--commits", type=Path, help="JSON lines of {sha, message} for --pr-metadata")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        if args.pr_metadata:
            resolved = resolve_base(root, args.base)
            added, _removed = collect_changes(root, resolved)
            findings = check_pr_metadata(
                title=os.environ.get("PR_TITLE", ""),
                body=os.environ.get("PR_BODY", ""),
                branch=os.environ.get("PR_BRANCH", ""),
                commits=_read_commits(args.commits),
                action_refs=[ref for _line, ref in new_action_refs(added, base_action_refs(root, resolved))],
            )
        else:
            findings = check_files(root, args.base, args.files)
    except RuntimeError as error:
        print(error, file=sys.stderr)
        return 2
    for finding in findings:
        print(finding, file=sys.stderr)
    return 1 if any(not f.warning for f in findings) else 0


if __name__ == "__main__":
    sys.exit(main())
