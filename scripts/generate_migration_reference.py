#!/usr/bin/env python3
"""Render the JDBC behavior-difference catalog into the migration skill's reference.

Reads ``jdbc/behavior_differences/<area>/<slug>.yaml`` and writes
``jdbc/migration-skill/references/behavior-differences.md`` with every entry whose
``status`` is ``allowed`` and ``is_breaking_change`` is true. Customers do not have the
repository's YAML files, so the skill ships this rendering instead.

Usage:
    python3 scripts/generate_migration_reference.py          # rewrite the reference
    python3 scripts/generate_migration_reference.py --check  # exit 1 if it is out of date
"""

import argparse
import re
import sys
from collections import defaultdict
from pathlib import Path

import yaml

REPO_ROOT = Path(__file__).resolve().parent.parent
CATALOG_DIR = REPO_ROOT / "jdbc" / "behavior_differences"
OUTPUT_PATH = REPO_ROOT / "jdbc" / "migration-skill" / "references" / "behavior-differences.md"

IMPACT_ORDER = {"high": 0, "medium": 1, "low": 2}
INTERNAL_MARKERS = re.compile(r"SNOW-\d+|snowflake-eng|snowhouse|NOMIRROR|\.cursor/|\.claude/", re.IGNORECASE)
BD_REFERENCE = re.compile(r"BD#(\d+)")
TICKET_SENTENCE = re.compile(r"\s*[^.\n]*\bSNOW-\d+[^.\n]*\.")


class CatalogError(Exception):
    pass


def load_entries() -> list[dict]:
    entries = []
    for path in sorted(CATALOG_DIR.glob("*/*.yaml")):
        data = yaml.safe_load(path.read_text())
        if not isinstance(data, dict):
            raise CatalogError(f"{path}: expected a mapping")
        data["slug"] = path.stem
        data["area"] = path.parent.name
        entries.append(data)
    return entries


def legacy_id_to_slug(entries: list[dict]) -> dict[str, str]:
    return {str(e["legacy_id"]): e["slug"] for e in entries if "legacy_id" in e}


def select(entries: list[dict]) -> list[dict]:
    chosen = [e for e in entries if e.get("status") == "allowed" and e.get("is_breaking_change") is True]
    return sorted(chosen, key=lambda e: (e["area"], IMPACT_ORDER.get(e.get("impact"), 3), e["slug"]))


def clean(text: str, slugs_by_legacy_id: dict[str, str]) -> str:
    def replace(match: re.Match) -> str:
        slug = slugs_by_legacy_id.get(match.group(1))
        return f"`{slug}`" if slug else "a related entry"

    return BD_REFERENCE.sub(replace, TICKET_SENTENCE.sub("", text)).strip()


def check_public_safe(entry: dict, rendered: str) -> None:
    hit = INTERNAL_MARKERS.search(rendered)
    if hit:
        raise CatalogError(
            f"{entry['area']}/{entry['slug']}: text mentions {hit.group(0)!r}, which must not reach the public skill"
        )


def render_entry(entry: dict, slugs_by_legacy_id: dict[str, str]) -> str:
    lines = [f"### {entry['name']}", "", f"- ID: `{entry['slug']}`", f"- Impact: {entry.get('impact', 'unknown')}"]
    sections = [
        ("4.x behavior", entry.get("old_driver_behavior")),
        ("5.x behavior", entry.get("new_driver_behavior")),
        ("What to do", entry.get("description")),
    ]
    for title, body in sections:
        if body:
            lines.extend(["", f"**{title}.** {clean(body, slugs_by_legacy_id)}"])
    rendered = "\n".join(lines)
    check_public_safe(entry, rendered)
    return rendered


def render(entries: list[dict]) -> str:
    slugs_by_legacy_id = legacy_id_to_slug(entries)
    chosen = select(entries)
    by_area: dict[str, list[dict]] = defaultdict(list)
    for entry in chosen:
        by_area[entry["area"]].append(entry)

    out = [
        "# Behavior differences between JDBC 4.x and 5.x",
        "",
        "Generated from the driver's behavior-difference catalog. Do not edit by hand.",
        f"It lists the {len(chosen)} differences that can make existing 4.x application code fail or behave differently on 5.x.",
        "Quote the ID of each difference you handled in your migration report.",
        "",
        "## Index",
        "",
        "| ID | Area | Impact | Title |",
        "| --- | --- | --- | --- |",
    ]
    for entry in chosen:
        title = entry["name"].replace("|", "\\|")
        out.append(f"| `{entry['slug']}` | {entry['area']} | {entry.get('impact', 'unknown')} | {title} |")

    for area in sorted(by_area):
        out.extend(["", f"## Area: {area}"])
        for entry in by_area[area]:
            out.extend(["", render_entry(entry, slugs_by_legacy_id)])
    return "\n".join(out) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="fail if the reference is out of date")
    args = parser.parse_args()

    try:
        content = render(load_entries())
    except CatalogError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    if args.check:
        current = OUTPUT_PATH.read_text() if OUTPUT_PATH.is_file() else ""
        if current != content:
            print(f"{OUTPUT_PATH.relative_to(REPO_ROOT)} is out of date; run this script without --check", file=sys.stderr)
            return 1
        return 0

    OUTPUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT_PATH.write_text(content)
    print(f"wrote {OUTPUT_PATH.relative_to(REPO_ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
