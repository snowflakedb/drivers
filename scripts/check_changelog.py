#!/usr/bin/env python3
"""File-based changelog check.

In-progress notes are one fragment per pull request under
``<component>/changelog/unreleased/``. The file name is ``<slug>.md`` and
the slug does not start with a number, so two pull requests do not have to
claim the next id. The file starts with ``category:`` metadata: breaking,
feature, change, bugfix, dependency, or internal. A fragment in a component
listed in ``BD_REGISTRIES`` may also carry ``behavior_differences:``, the
registry entries the note describes; each ``allowed`` entry needs one.

Notes that already shipped stay in ``<component>/CHANGELOG.md`` under their
``## <version>`` heading until a release is cut. Without an override, a pull
request must not edit those sections. Cutting a release moves fragments from
``unreleased/`` into a new ``<component>/changelog/<version>/`` directory. A
version directory that already exists on the comparison base is frozen, unless
``scripts/changelog_freeze_ignore.txt`` lists it. Each line of that file is
``<component>/<version>``; a listed folder accepts added and moved-unchanged
fragments and a changed ``## <version>`` section until the line is removed.
Edited, renamed, and deleted fragments stay errors. The file is absent by default.

A version directory may hold a ``.release`` file with a ``date:`` line, which
the rendered heading shows, and a ``deferred: <slug>.md`` line for each
fragment the release leaves in ``unreleased/``. With ``--base``, the check
fails when a version directory that is absent from the base and belongs to a
component in ``_DEFERRED_LIST_COMPONENTS`` leaves one of the base's
``unreleased/`` fragments in place without such a line. A fragment that
reaches the base after the release was cut then fails the check instead of
staying behind unnoticed. Fragments the change itself adds to ``unreleased/``
need no line.

``--allow-released-edits`` lifts the freeze on version folders and shipped
sections, so files may be added to them, edited, or deleted. CI sets
``CHANGELOG_ALLOW_RELEASED_EDITS`` to ``1``, which turns the flag on, when
the pull request carries the ``changelog:edit-released-versions`` label. The
problems the flag lifts are printed as warnings.

With ``--base``, every bullet in an unreleased fragment the change adds or
modifies ends with ``(snowflakedb/drivers#N)``. A missing link or ``#TBD``
is only a warning unless ``--strict-links`` or ``--pr-number`` is given; with
``--pr-number``, added fragments also cite that number. ``--pr-base`` replaces
``--base`` for these link checks only, so a pull request stacked on another
branch is not held to the fragments that branch adds. With
``--allow-released-edits``, fragments the change adds to or edits in released
version folders are checked the same way, except that they cite the pull
request that made each change rather than ``--pr-number``.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

# Suffix on a fragment file, then the section label rendered into CHANGELOG.md.
# The first six are the sections new entries use. The last three are labels
# that already shipped in component changelogs.
CATEGORIES: dict[str, str] = {
    "breaking": "Breaking changes",
    "feature": "New features",
    "change": "Changes",
    "bugfix": "Bug fixes",
    "dependency": "Dependencies",
    "internal": "Internal changes",
    "internal-improvements": "Internal improvements",
    "test-improvements": "Test improvements",
    "known-issues": "Known issues",
}

_LABEL_TO_CATEGORY = {label: key for key, label in CATEGORIES.items()}

# New notes use these six. The other CATEGORIES keys are labels that already
# shipped; a version folder may still contain them.
_RELEASE_NOTE_CATEGORY_ORDER = (
    "breaking",
    "feature",
    "change",
    "bugfix",
    "dependency",
    "internal",
)
RELEASE_NOTE_CATEGORIES: frozenset[str] = frozenset(_RELEASE_NOTE_CATEGORY_ORDER)
# Test-only upcoming notes are not release notes.
OMITTED_FROM_UNRELEASED: frozenset[str] = frozenset({"test-improvements"})
_CATEGORY_ON_MIGRATE = {"internal-improvements": "internal"}

_VERSION_RE = re.compile(
    r"^(?P<prefix>v)?(?P<major>[0-9]+)\.(?P<minor>[0-9]+)\.(?P<patch>[0-9]+)"
    r"(?:-(?P<pre>[0-9A-Za-z.-]+))?(?:\+(?P<build>[0-9A-Za-z.-]+))?\Z"
)
VERSION_RE = _VERSION_RE
_VERSION_HEADING_RE = re.compile(
    r"^(?P<version>v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)"
    r"(?:\s+\((?P<date>[^)]*)\))?\s*\Z"
)
_SLUG_RE = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
_LABEL_RE = re.compile(r"^([A-Za-z][A-Za-z ]*):$")
_UPCOMING_POINTER = "In-progress notes are files under `changelog/unreleased/`."
# The Node.js changelog is still a hand-written draft without fragment files.
_SKIPPED_COMPONENTS: frozenset[str] = frozenset({"nodejs"})

# Components with a one-file-per-entry behavior-difference registry, keyed by
# component directory. A fragment in one of these components may list registry
# entries in ``behavior_differences:``, and every entry whose status is
# ``allowed`` has to be listed by at least one of the component's fragments.
BD_REGISTRIES: dict[str, str] = {"dotnet": "dotnet/behavior_differences"}
_BD_FIELD = "behavior_differences:"
_BD_ID_RE = re.compile(r"^BD#(?P<slug>[a-z0-9]+(?:-[a-z0-9]+)*)$")
_BD_STATUS_RE = re.compile(r"""^status:\s*(?P<q>["']?)(?P<status>[A-Za-z_]+)(?P=q)\s*(?:#.*)?$""", re.M)
_BD_STATUS_NEEDING_FRAGMENT = "allowed"


@dataclass(frozen=True)
class SectionRules:
    """Per-component changes to how release sections are rendered.

    ``fold`` renders a category under another category's heading, listed first.
    ``hide`` keeps a category out of the component's unreleased notes and out of
    its rendered sections. Rendering rules apply to version folders newer than
    ``after``; older sections in ``CHANGELOG.md`` are frozen and must keep matching
    their folders.
    """

    fold: dict[str, str]
    hide: frozenset[str]
    after: str


_SECTION_RULES: dict[str, SectionRules] = {
    "odbc": SectionRules(
        fold={"breaking": "change"},
        hide=frozenset({"internal", "internal-improvements"}),
        after="v4.3.0",
    ),
}

_DEFERRED_LIST_COMPONENTS: frozenset[str] = frozenset({"odbc"})


@dataclass(frozen=True)
class DiffEntry:
    status: str
    path: str
    old_path: str | None


@dataclass
class LegacySection:
    """One ``##`` block of a monolithic CHANGELOG.md.

    ``blocks`` keeps repeated section labels in the order they appear.
    ``v4.0.0-rc3`` has two ``Bug fixes:`` groups, and merging them would
    move the second group up next to the first.
    """

    version: str | None
    date: str | None
    blocks: list[tuple[str, list[str]]]


def _prerelease_key(pre: str) -> tuple[tuple[int, int | str], ...]:
    return tuple(
        (0, int(chunk)) if chunk.isdigit() else (1, chunk.casefold())
        for piece in re.split(r"[.-]", pre)
        if piece
        for chunk in re.findall(r"[0-9]+|[^0-9]+", piece)
    )


def version_sort_key(name: str) -> tuple:
    """Order key for release folder names; the largest key is the newest release.

    A final release sorts ahead of its prereleases. Within a prerelease, runs
    of digits compare as numbers and text compares without regard to case
    across ``.`` and ``-`` separators, so ``rc2`` is older than ``rc10``,
    ``RC1`` is older than ``rc2``, and ``rc1`` is older than ``rc.2``. Build
    metadata after ``+`` does not affect the order.
    """
    match = _VERSION_RE.match(name)
    if match is None:
        return (0, 0, 0, (0,))
    pre = match.group("pre")
    pre_key: tuple = (0, _prerelease_key(pre)) if pre else (1,)
    return (
        int(match.group("major")),
        int(match.group("minor")),
        int(match.group("patch")),
        pre_key,
    )


def parse_fragment_slug(filename: str) -> str | None:
    if not filename.endswith(".md"):
        return None
    slug = filename[: -len(".md")]
    if _SLUG_RE.match(slug) is None or _slug_has_numeric_id(slug):
        return None
    return slug


def fragment_text(category: str, body: str) -> str:
    """Fragment file: category metadata, then the changelog bullets."""
    if not body.endswith("\n"):
        body += "\n"
    return f"---\ncategory: {category}\n---\n\n{body}"


@dataclass(frozen=True)
class FragmentMetadata:
    category: str | None
    behavior_differences: tuple[str, ...]
    body: str
    errors: list[str]


def parse_bd_list(value: str) -> tuple[tuple[str, ...], list[str]]:
    """Parse ``[BD#slug, BD#other]`` into ids, with an error per malformed item."""
    if not (value.startswith("[") and value.endswith("]")):
        return (), ["behavior_differences must be a list such as [BD#some-slug]"]
    items = [item.strip() for item in value[1:-1].split(",")]
    if items == [""]:
        return (), ["behavior_differences is empty"]
    ids: list[str] = []
    errors: list[str] = []
    for item in items:
        if _BD_ID_RE.match(item) is None:
            errors.append(f"behavior_differences item {item!r} is not BD#<kebab-case-slug>")
        elif item in ids:
            errors.append(f"behavior_differences lists {item} more than once")
        else:
            ids.append(item)
    return tuple(ids), errors


def parse_fragment(text: str) -> FragmentMetadata:
    if not text.startswith("---\n"):
        return FragmentMetadata(None, (), text, ["fragment must start with category metadata"])
    rest = text[len("---\n") :]
    end = rest.find("\n---\n")
    if end < 0:
        return FragmentMetadata(
            None, (), text, ["fragment metadata is missing its closing fence"]
        )
    header = rest[:end]
    body = rest[end + len("\n---\n") :]
    if body.startswith("\n"):
        body = body[1:]
    errors: list[str] = []
    category: str | None = None
    bd_ids: tuple[str, ...] | None = None
    for line in header.splitlines():
        if not line.strip():
            continue
        if line.startswith(_BD_FIELD):
            if bd_ids is not None:
                errors.append("behavior_differences is set more than once")
                continue
            bd_ids, bd_errors = parse_bd_list(line[len(_BD_FIELD) :].strip())
            errors.extend(bd_errors)
            continue
        if not line.startswith("category:"):
            errors.append("only category and behavior_differences fields are allowed in fragment metadata")
            continue
        value = line[len("category:") :].strip()
        if category is not None:
            errors.append("category is set more than once")
        elif value not in CATEGORIES:
            errors.append(f"unknown category {value!r}")
        else:
            category = value
    if category is None and not errors:
        errors.append("fragment metadata needs a category")
    return FragmentMetadata(category, bd_ids or (), body, errors)


def split_fragment(text: str) -> tuple[str | None, str, list[str]]:
    """Return ``(category, bullet body, errors)`` for one fragment file."""
    parsed = parse_fragment(text)
    return parsed.category, parsed.body, parsed.errors


def bullet_lines(text: str) -> list[str]:
    """Parent bullets and the indented continuation lines that belong to them."""
    _category, body, errors = split_fragment(text)
    source = body if not errors else text
    lines: list[str] = []
    for line in source.splitlines():
        if line.startswith("- "):
            lines.append(line)
        elif lines and line.startswith((" ", "\t")):
            lines.append(line)
    return lines


def bullet_words(bullet: str) -> list[str]:
    text = bullet[2:] if bullet.startswith("- ") else bullet
    return re.findall(r"[A-Za-z0-9]+", text.lower())


def slug_from_words(words: list[str], count: int) -> str:
    slug = "-".join(words[:count])
    return slug or "entry"


def _slug_has_numeric_id(slug: str) -> bool:
    return slug.split("-", 1)[0].isdigit()


def _slug_text(bullet: str) -> str:
    return bullet.split("\n", 1)[0]


def _unique_slug(words: list[str], taken: set[str]) -> str:
    limit = max(len(words), 1)
    chosen = ""
    for count in range(min(4, limit), limit + 1):
        candidate = slug_from_words(words, count)
        if not _slug_has_numeric_id(candidate) and candidate not in taken:
            chosen = candidate
            break
    if not chosen:
        chosen = slug_from_words(words, limit) or "entry"
        if _slug_has_numeric_id(chosen):
            chosen = f"entry-{chosen}"
    candidate = chosen
    suffix = 2
    while candidate in taken:
        candidate = f"{chosen}-{suffix}"
        suffix += 1
    return candidate


def assign_slugs(bullets: list[str]) -> list[str]:
    """Pick a slug from each bullet's own words.

    Identical bullets share a slug. Different bullets grow the slug until
    the names differ. A slug that is still taken gains a numeric suffix
    after the first word, so two short notes cannot overwrite one file.
    """
    taken: set[str] = set()
    by_text: dict[str, str] = {}
    slugs: list[str] = []
    for bullet in bullets:
        existing = by_text.get(bullet)
        if existing is not None:
            slugs.append(existing)
            continue
        slug = _unique_slug(bullet_words(_slug_text(bullet)), taken)
        taken.add(slug)
        by_text[bullet] = slug
        slugs.append(slug)
    return slugs


def discover_components(root: Path) -> list[Path]:
    found: list[Path] = []
    for child in sorted(root.iterdir()):
        if not child.is_dir() or child.is_symlink() or child.name in _SKIPPED_COMPONENTS:
            continue
        if (child / "CHANGELOG.md").is_file() or (child / "changelog").is_dir():
            found.append(child)
    return found


def parse_legacy(text: str, path: str) -> tuple[list[LegacySection], list[str]]:
    """Split a monolithic CHANGELOG.md into upcoming notes and version sections."""
    errors: list[str] = []
    releases: list[LegacySection] = []
    current: LegacySection | None = None
    block: list[str] | None = None

    for line_number, line in enumerate(text.splitlines(), 1):
        if line.startswith("## "):
            title = line[3:].strip()
            block = None
            if title == "Upcoming Release":
                current = LegacySection(version=None, date=None, blocks=[])
                releases.append(current)
                continue
            match = _VERSION_HEADING_RE.match(title)
            if match is None:
                errors.append(f"{path}:{line_number}: unrecognized changelog heading {title!r}")
                current = None
                continue
            date = match.group("date")
            current = LegacySection(
                version=match.group("version"),
                date=date.strip() if date else None,
                blocks=[],
            )
            releases.append(current)
            continue
        if line.startswith("# ") or line == _UPCOMING_POINTER:
            continue
        if not line.strip():
            continue
        label = _LABEL_RE.match(line)
        if label:
            name = label.group(1)
            category = _LABEL_TO_CATEGORY.get(name)
            if category is None:
                errors.append(f"{path}:{line_number}: unknown changelog section {name!r}")
                continue
            if current is None:
                errors.append(f"{path}:{line_number}: section {name!r} is outside a release")
                continue
            block = []
            current.blocks.append((category, block))
            continue
        if line.startswith("- "):
            if current is None or block is None:
                errors.append(f"{path}:{line_number}: bullet is outside a changelog section")
                continue
            block.append(line)
            continue
        if line.startswith((" ", "\t")):
            if current is None or block is None:
                errors.append(f"{path}:{line_number}: continuation line is outside a bullet")
                continue
            block.append(line)
            continue
        errors.append(f"{path}:{line_number}: expected a heading, a section label, or a bullet")
    return releases, errors


def upcoming_body(text: str) -> str:
    match = re.search(r"^## Upcoming Release\s*$", text, re.M)
    if match is None:
        return ""
    rest = text[match.end() :]
    nxt = re.search(r"^## ", rest, re.M)
    body = rest[: nxt.start()] if nxt else rest
    return body.strip()


def _upcoming_region(text: str) -> str:
    """Upcoming Release only. Released sections are frozen by byte compare."""
    if re.search(r"^## Upcoming Release\s*$", text, re.M) is None:
        return ""
    return "## Upcoming Release\n" + upcoming_body(text) + "\n"


def version_sections(text: str) -> dict[str, str]:
    """Map a released version to its ``##`` section, heading included."""
    matches = list(re.finditer(r"^## .+$", text, re.M))
    sections: dict[str, str] = {}
    for index, match in enumerate(matches):
        title = match.group(0)[3:].strip()
        parsed = _VERSION_HEADING_RE.match(title)
        if parsed is None:
            continue
        start = match.start()
        end = matches[index + 1].start() if index + 1 < len(matches) else len(text)
        sections[parsed.group("version")] = text[start:end].strip()
    return sections


def _rendered_section(folder: Path) -> str:
    date, _deferred, _errors = read_release_file(folder / ".release")
    heading = f"## {folder.name}"
    if date:
        heading += f" ({date})"
    body = "\n".join(_render_version_body(folder)).strip("\n")
    if not body:
        return heading
    return f"{heading}\n\n{body}"


def _fragments_by_category(folder: Path) -> dict[str, list[Path]]:
    grouped: dict[str, list[Path]] = {key: [] for key in CATEGORIES}
    if not folder.is_dir():
        return grouped
    for path in folder.iterdir():
        if not path.is_file():
            continue
        if parse_fragment_slug(path.name) is None:
            continue
        category, _body, errors = split_fragment(path.read_text(encoding="utf-8"))
        if category is None or errors:
            continue
        grouped[category].append(path)
    for paths in grouped.values():
        paths.sort(key=lambda item: item.name)
    return grouped


def _is_newer_than(folder_name: str, after: str) -> bool:
    return _VERSION_RE.match(folder_name) is not None and (
        version_sort_key(folder_name) > version_sort_key(after)
    )


def _hidden_categories(component: str, folder_name: str) -> frozenset[str]:
    rules = _SECTION_RULES.get(component)
    if rules is None:
        return frozenset()
    if folder_name == "unreleased" or _is_newer_than(folder_name, rules.after):
        return rules.hide
    return frozenset()


def _folded_categories(component: str, folder_name: str) -> dict[str, str]:
    rules = _SECTION_RULES.get(component)
    if rules is None or not _is_newer_than(folder_name, rules.after):
        return {}
    return rules.fold


def _render_version_body(folder: Path) -> list[str]:
    """Group a release by section, applying the component's fold and hide rules.

    Filenames do not carry a sequence number.
    """
    component = folder.parent.parent.name
    grouped = _fragments_by_category(folder)
    for source, target in _folded_categories(component, folder.name).items():
        grouped[target] = grouped[source] + grouped[target]
        grouped[source] = []
    for category in _hidden_categories(component, folder.name):
        grouped[category] = []
    lines: list[str] = []
    for category, paths in grouped.items():
        if not paths:
            continue
        lines.append(f"{CATEGORIES[category]}:")
        lines.append("")
        for path in paths:
            lines.append(_fragment_body(path))
        lines.append("")
    return lines


def _fragment_body(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    _category, body, errors = split_fragment(text)
    if errors:
        body = text
    if body.endswith("\n"):
        body = body[:-1]
    return body


def read_release_file(path: Path) -> tuple[str | None, list[str], list[str]]:
    """Return the date, the deferred fragment names, and the format errors of a ``.release`` file."""
    if not path.is_file():
        return None, [], []
    errors: list[str] = []
    date: str | None = None
    deferred: list[str] = []
    text = path.read_text(encoding="utf-8")
    if text and not text.endswith("\n"):
        errors.append(f"{path}: .release must end with a newline")
    for line_number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        if line.startswith("date:"):
            value = line[len("date:") :].strip()
            if not value:
                errors.append(f"{path}:{line_number}: date is empty")
            elif date is not None:
                errors.append(f"{path}:{line_number}: date is set more than once")
            else:
                date = value
            continue
        if line.startswith("deferred:"):
            name = line[len("deferred:") :].strip()
            if parse_fragment_slug(name) is None:
                errors.append(f"{path}:{line_number}: deferred must name a <slug>.md fragment")
            elif name in deferred:
                errors.append(f"{path}:{line_number}: {name} is deferred more than once")
            else:
                deferred.append(name)
            continue
        errors.append(f"{path}:{line_number}: only date and deferred fields are allowed in .release")
    return date, deferred, errors


def validate_fragment(path: Path, *, released: bool) -> list[str]:
    if parse_fragment_slug(path.name) is None:
        return [
            f"{path}: fragment file name must be <slug>.md "
            "and the slug does not start with a number"
        ]
    errors: list[str] = []
    text = path.read_text(encoding="utf-8")
    if not text.endswith("\n"):
        errors.append(f"{path}: fragment must end with a newline")
    category, body, meta_errors = split_fragment(text)
    errors.extend(f"{path}: {error}" for error in meta_errors)
    if category is not None and not released and category not in RELEASE_NOTE_CATEGORIES:
        allowed = ", ".join(_RELEASE_NOTE_CATEGORY_ORDER)
        errors.append(
            f"{path}: unreleased notes use {allowed}. "
            f"{category} is only valid in a released version folder."
        )
    if meta_errors:
        return errors
    body = body.strip("\n")
    if not body:
        errors.append(f"{path}: fragment is empty")
        return errors
    saw_bullet = False
    for line_number, line in enumerate(body.split("\n"), 1):
        if line.startswith("- "):
            saw_bullet = True
            if not line[2:].strip():
                errors.append(f"{path}:{line_number}: bullet is empty")
        elif line.startswith((" ", "\t")) or line == "":
            if line.startswith((" ", "\t")) and not saw_bullet:
                errors.append(f"{path}:{line_number}: continuation line is outside a bullet")
        else:
            errors.append(f"{path}:{line_number}: expected a markdown bullet starting with '- '")
    if not saw_bullet:
        errors.append(f"{path}: fragment has no changelog bullet")
    return errors


def validate_tree(root: Path) -> list[str]:
    errors: list[str] = []
    for component in discover_components(root):
        changelog = component / "changelog"
        rendered = component / "CHANGELOG.md"
        rel_changelog = changelog.relative_to(root)
        if not changelog.is_dir():
            errors.append(f"{rel_changelog}: missing changelog directory")
            continue
        if not rendered.is_file():
            errors.append(f"{rendered.relative_to(root)}: missing generated changelog")
            continue
        errors.extend(_validate_changelog_dir(root, changelog))
        actual = rendered.read_text(encoding="utf-8")
        if upcoming_body(actual) != _UPCOMING_POINTER:
            errors.append(
                f"{rendered.relative_to(root)}: Upcoming Release must be only "
                f"the pointer to {rel_changelog / 'unreleased'}."
            )
        sections = version_sections(actual)
        for path in sorted(changelog.iterdir()):
            if not path.is_dir() or _VERSION_RE.match(path.name) is None:
                continue
            expected = _rendered_section(path)
            found = sections.get(path.name)
            rel = path.relative_to(root)
            if found is None:
                errors.append(f"{rendered.relative_to(root)}: missing section for {rel}.")
            elif found != expected:
                errors.append(
                    f"{rendered.relative_to(root)}: section {path.name} does not match {rel}. "
                    "Run `python3 scripts/check_changelog.py --render`."
                )
    return errors


def _fragment_citations(changelog: Path) -> list[tuple[Path, tuple[str, ...]]]:
    """Fragments under ``unreleased/`` and version folders that list behavior differences."""
    cited: list[tuple[Path, tuple[str, ...]]] = []
    if not changelog.is_dir():
        return cited
    for folder in sorted(changelog.iterdir()):
        if not folder.is_dir() or folder.is_symlink():
            continue
        if folder.name != "unreleased" and _VERSION_RE.match(folder.name) is None:
            continue
        for path in sorted(folder.iterdir()):
            if path.is_symlink() or not path.is_file() or parse_fragment_slug(path.name) is None:
                continue
            ids = parse_fragment(path.read_text(encoding="utf-8")).behavior_differences
            if ids:
                cited.append((path, ids))
    return cited


def read_bd_statuses(
    root: Path, registry: str
) -> tuple[dict[str, tuple[Path, str | None]], list[str]]:
    """Map ``BD#<slug>`` to its registry file and top-level ``status`` value.

    The id is the file stem, so two areas holding the same slug would name one
    entry; each later file is reported as a duplicate instead of replacing it.
    """
    entries: dict[str, tuple[Path, str | None]] = {}
    errors: list[str] = []
    folder = root / registry
    if not folder.is_dir():
        return entries, errors
    for path in sorted(folder.glob("*/*.yaml")):
        bd_id = f"BD#{path.stem}"
        if bd_id in entries:
            errors.append(
                f"{path.relative_to(root)}: {bd_id} is also defined by "
                f"{entries[bd_id][0].relative_to(root)}; slugs are unique across areas"
            )
            continue
        match = _BD_STATUS_RE.search(path.read_text(encoding="utf-8", errors="replace"))
        entries[bd_id] = (path, match.group("status") if match else None)
    return entries, errors


def validate_bd_citations(root: Path) -> list[str]:
    errors: list[str] = []
    supported = ", ".join(sorted(BD_REGISTRIES))
    for component in discover_components(root):
        if component.name in BD_REGISTRIES:
            continue
        for path, _ids in _fragment_citations(component / "changelog"):
            errors.append(
                f"{path.relative_to(root)}: behavior_differences is only supported "
                f"in {supported} fragments"
            )
    for component, registry in sorted(BD_REGISTRIES.items()):
        entries, duplicate_errors = read_bd_statuses(root, registry)
        errors.extend(duplicate_errors)
        cited: set[str] = set()
        for path, ids in _fragment_citations(root / component / "changelog"):
            for bd_id in ids:
                cited.add(bd_id)
                if bd_id not in entries:
                    errors.append(
                        f"{path.relative_to(root)}: {bd_id} has no entry under {registry}/"
                    )
        for bd_id, (path, status) in entries.items():
            if status == _BD_STATUS_NEEDING_FRAGMENT and bd_id not in cited:
                errors.append(
                    f"{path.relative_to(root)}: status {_BD_STATUS_NEEDING_FRAGMENT} needs a "
                    f"changelog fragment under {component}/changelog/ whose "
                    f"behavior_differences lists {bd_id}"
                )
    return errors


def _validate_changelog_dir(root: Path, changelog: Path) -> list[str]:
    errors: list[str] = []
    rel = changelog.relative_to(root)
    for path in sorted(changelog.iterdir()):
        if path.is_symlink():
            errors.append(f"{path.relative_to(root)}: changelog entries must be regular files")
            continue
        if path.is_file():
            errors.append(
                f"{path.relative_to(root)}: fragments belong in {rel / 'unreleased'} "
                "or a version folder"
            )
            continue
        if not path.is_dir():
            errors.append(f"{path.relative_to(root)}: unexpected changelog entry")
            continue
        if path.name == "unreleased":
            errors.extend(_validate_bucket(root, path, released=False))
        elif _VERSION_RE.match(path.name):
            errors.extend(_validate_bucket(root, path, released=True))
        else:
            errors.append(
                f"{path.relative_to(root)}: directory must be 'unreleased' or a version "
                "such as v1.2.3"
            )
    return errors


def _validate_bucket(root: Path, folder: Path, *, released: bool) -> list[str]:
    errors: list[str] = []
    component = folder.parent.parent.name
    hidden = _hidden_categories(component, folder.name)
    for path in sorted(folder.iterdir()):
        rel = path.relative_to(root)
        if path.is_symlink() or not path.is_file():
            errors.append(f"{rel}: changelog folder must contain only fragment files")
            continue
        if path.name == ".gitkeep" and not released:
            continue
        if path.name == ".release" and released:
            _date, _deferred, release_errors = read_release_file(path)
            errors.extend(release_errors)
            continue
        errors.extend(validate_fragment(path, released=released))
        if not hidden:
            continue
        category, _body, meta_errors = split_fragment(path.read_text(encoding="utf-8"))
        if category in hidden and not meta_errors:
            errors.append(f"{rel}: {component} does not record {category} changes.")
    return errors


def _resolve_base(root: Path, base: str) -> str:
    parts = base.rsplit("/", 1)

    if len(parts) != 2:
        return base

    requested_remote, branch = parts
    result = _git(root, "rev-parse", "--abbrev-ref", "--symbolic-full-name", f"{branch}@{{u}}")
    if result.returncode == 0:
        return result.stdout.strip()

    print("Can't find remote. Falling back to origin")
    return f"origin/{branch}"


def _git(root: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=root,
        check=False,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )


def _git_ok(root: Path, *args: str) -> str:
    result = _git(root, *args)
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip()
        raise RuntimeError(f"git {' '.join(args)} failed: {detail}")
    return result.stdout


def parse_name_status(text: str) -> list[DiffEntry]:
    entries: list[DiffEntry] = []
    for line in text.splitlines():
        if not line:
            continue
        parts = line.split("\t")
        status = parts[0]
        if status.startswith(("R", "C")) and len(parts) == 3:
            entries.append(DiffEntry(status=status, path=parts[2], old_path=parts[1]))
        elif len(parts) == 2:
            entries.append(DiffEntry(status=status, path=parts[1], old_path=None))
        else:
            entries.append(DiffEntry(status=status, path=parts[-1], old_path=None))
    return entries


def _show_file(root: Path, base: str, rel: str) -> str | None:
    result = _git(root, "show", f"{base}:{rel}")
    if result.returncode != 0:
        return None
    return result.stdout


FREEZE_IGNORE_FILE = Path("scripts") / "changelog_freeze_ignore.txt"


def freeze_ignored_versions(root: Path) -> dict[str, set[str]]:
    path = root / FREEZE_IGNORE_FILE
    if not path.is_file():
        return {}
    ignored: dict[str, set[str]] = defaultdict(set)
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        component, _, version = line.partition("/")
        if _VERSION_RE.match(version):
            ignored[component].add(version)
    return ignored


def _base_versions(root: Path, base: str, component: str) -> set[str]:
    result = _git(root, "ls-tree", "--name-only", f"{base}:{component}/changelog")
    if result.returncode != 0:
        return set()
    return {name for name in result.stdout.splitlines() if _VERSION_RE.match(name)}


def _base_unreleased(root: Path, base: str, component: str) -> set[str]:
    result = _git(root, "ls-tree", "--name-only", f"{base}:{component}/changelog/unreleased")
    if result.returncode != 0:
        return set()
    return set(result.stdout.splitlines())


def _diff_entries(root: Path, base: str) -> list[DiffEntry]:
    diff = _git_ok(
        root,
        "diff",
        "--name-status",
        "--find-renames=100%",
        "-M100%",
        "-l5000",
        base,
    )
    entries = parse_name_status(diff)
    others = _git_ok(root, "ls-files", "--others", "--exclude-standard")
    for path in others.splitlines():
        entries.append(DiffEntry(status="A", path=path, old_path=None))
    return entries


def _classify(path: str) -> tuple[str, str, str | None, str | None] | None:
    """Return (component, kind, version, filename) for a changelog path.

    kind is ``rendered``, ``unreleased``, ``version``, or ``other``.
    """
    parts = path.split("/")
    if len(parts) == 2 and parts[1] == "CHANGELOG.md":
        return parts[0], "rendered", None, None
    if len(parts) < 3 or parts[1] != "changelog":
        return None
    component = parts[0]
    if len(parts) == 3:
        return component, "other", None, parts[2]
    if len(parts) > 4:
        return component, "other", parts[2], "/".join(parts[3:])
    bucket, filename = parts[2], parts[3]
    if bucket == "unreleased":
        return component, "unreleased", None, filename
    if _VERSION_RE.match(bucket):
        return component, "version", bucket, filename
    return component, "other", bucket, filename


def _worktree_bullets(folder: Path) -> dict[str, list[str]]:
    bullets: dict[str, list[str]] = {}
    for category, paths in _fragments_by_category(folder).items():
        lines: list[str] = []
        for path in paths:
            lines.extend(bullet_lines(path.read_text(encoding="utf-8")))
        if lines:
            bullets[category] = lines
    return bullets


@dataclass(frozen=True)
class Findings:
    errors: list[str]
    warnings: list[str]


EDIT_RELEASED_LABEL = "changelog:edit-released-versions"


@dataclass(frozen=True)
class _ReleasedEdit:
    """A change to a released version, reported as an ``error`` or, when allowed, a ``warning``."""

    error: str
    warning: str


def _released_edit(subject: str, component: str) -> _ReleasedEdit:
    return _ReleasedEdit(
        f"{subject} is already released and cannot change. "
        f"Add notes under {component}/changelog/unreleased/.",
        f"{subject} is already released; {EDIT_RELEASED_LABEL} allows changing it.",
    )


def validate_against_base(root: Path, base: str, *, allow_released_edits: bool = False) -> Findings:
    """Check the change from ``base`` to the worktree.

    ``allow_released_edits`` lets the change add, edit, or delete version
    folders and ``CHANGELOG.md`` sections that already exist on ``base``. Each
    such change is then returned once as a warning instead of an error.
    """
    resolved = _git(root, "rev-parse", "--verify", f"{base}^{{commit}}")
    if resolved.returncode != 0:
        return Findings([f"unknown git revision {base!r}"], [])
    base_commit = resolved.stdout.strip()

    errors: list[str] = []
    ignored = freeze_ignored_versions(root)
    released_edits: list[_ReleasedEdit] = []
    frozen: dict[str, set[str]] = {}
    base_releases: dict[str, list[LegacySection]] = {}
    for component in discover_components(root):
        name = component.name
        frozen[name] = _base_versions(root, base_commit, name) - ignored.get(name, set())
        legacy_text = _show_file(root, base_commit, f"{name}/CHANGELOG.md")
        if legacy_text is None:
            base_releases[name] = []
            continue
        releases, parse_errors = parse_legacy(
            _upcoming_region(legacy_text), f"{name}/CHANGELOG.md"
        )
        errors.extend(parse_errors)
        base_releases[name] = releases

    def is_released(component: str, version: str | None) -> bool:
        if component not in frozen:
            frozen[component] = _base_versions(root, base_commit, component)
        return version in frozen[component]

    new_version_entries: dict[tuple[str, str], list[DiffEntry]] = defaultdict(list)
    for entry in _diff_entries(root, base_commit):
        paths = [entry.path]
        if entry.old_path:
            paths.append(entry.old_path)
        for path in paths:
            classified = _classify(path)
            if classified is None:
                continue
            component, kind, version, _filename = classified
            if kind == "version" and is_released(component, version):
                released_edits.append(_released_edit(f"{component}/changelog/{version}", component))
                break
        classified = _classify(entry.path)
        if classified is None:
            continue
        component, kind, version, _filename = classified
        if kind == "version" and not is_released(component, version):
            new_version_entries[(component, version)].append(entry)
        elif kind == "other" and path_is_changelog(entry.path):
            errors.append(
                f"{entry.path}: fragments belong in changelog/unreleased/ or a version folder"
            )

    for (component, version), entries in sorted(new_version_entries.items()):
        errors.extend(_validate_new_version(component, version, entries))
        if component in _DEFERRED_LIST_COMPONENTS and version not in _base_versions(
            root, base_commit, component
        ):
            errors.extend(_undeferred_fragments(root, base_commit, component, version))
    section_edits, section_errors = _freeze_shipped_sections(root, base_commit, ignored)
    released_edits.extend(section_edits)
    errors.extend(section_errors)
    errors.extend(_upcoming_notes_preserved(root, base_releases, frozen))

    unique = list(dict.fromkeys(released_edits))
    if allow_released_edits:
        return Findings(errors, [item.warning for item in unique])
    errors.extend(item.error for item in unique)
    return Findings(errors, [])


# The org is joined at runtime: the public mirror rewrites the literal
# `snowflakedb/drivers` to `snowflakedb/drivers`, which would make the internal
# and public link patterns identical.
_INTERNAL_REPO = "snowflake-eng" + "/drivers"
_PR_LINK_END_RE = re.compile(rf"\({re.escape(_INTERNAL_REPO)}#(?P<number>\d+)\)\s*$")
_PR_LINK_RE = re.compile(rf"\({re.escape(_INTERNAL_REPO)}#\d+\)")
_PUBLIC_LINK_RE = re.compile(r"snowflakedb/drivers#\d+")
_TBD_LINK_RE = re.compile(r"#TBD\b", re.I)
_IRREGULAR_PAST_TENSE: frozenset[str] = frozenset(
    {
        "began", "bound", "brought", "built", "cut", "did", "drew", "fed", "fell",
        "felt", "found", "froze", "gave", "got", "held", "hid", "kept", "led",
        "left", "let", "lost", "made", "met", "overrode", "put", "ran", "read",
        "rebuilt", "reset", "rewrote", "sent", "set", "shut", "sold", "split",
        "spent", "struck", "took", "told", "undid", "upheld", "won", "wrote",
    }
)


def _fragment_bullets(text: str) -> list[tuple[int, str]]:
    """``(line number, text)`` of each top-level bullet, joined with its wrapped lines.

    Indented sub-bullets are not part of the parent text, so the PR link sits on
    the parent bullet or on its wrapped continuation lines.
    """
    lines = text.splitlines()
    start = 0
    if lines and lines[0].strip() == "---":
        for index in range(1, len(lines)):
            if lines[index].strip() == "---":
                start = index + 1
                break
    bullets: list[tuple[int, list[str]]] = []
    in_sub_bullet = False
    for index in range(start, len(lines)):
        line = lines[index]
        if line.startswith("- "):
            bullets.append((index + 1, [line[2:].strip()]))
            in_sub_bullet = False
        elif bullets and line.startswith((" ", "\t")):
            stripped = line.strip()
            if stripped.startswith(("- ", "* ")):
                in_sub_bullet = True
            elif stripped and not in_sub_bullet:
                bullets[-1][1].append(stripped)
    return [(number, " ".join(parts)) for number, parts in bullets]


def check_bullet_links(
    rel: str, text: str, *, added: bool, pr_number: int | None, strict: bool
) -> Findings:
    errors: list[str] = []
    warnings: list[str] = []
    strict = strict or pr_number is not None
    for line_number, bullet in _fragment_bullets(text):
        where = f"{rel}:{line_number}"
        word = re.match(r"[A-Za-z]+", bullet)
        if word is None or not (
            word.group().lower().endswith("ed") or word.group().lower() in _IRREGULAR_PAST_TENSE
        ):
            first = bullet.split(" ", 1)[0]
            warnings.append(
                f"{where}: bullet starts with {first!r}; changelog bullets start with "
                "a past-tense verb such as Added or Fixed"
            )
        public = _PUBLIC_LINK_RE.search(bullet)
        if public is not None:
            errors.append(
                f"{where}: cites {public.group()}; cite {_INTERNAL_REPO}#N, "
                "the pull request number in this repository"
            )
            continue
        match = _PR_LINK_END_RE.search(bullet)
        if match is None:
            if _PR_LINK_RE.search(bullet):
                errors.append(f"{where}: bullet must end with its ({_INTERNAL_REPO}#N) link")
                continue
            reason = (
                "cites #TBD instead of a pull request number"
                if _TBD_LINK_RE.search(bullet)
                else f"has no ({_INTERNAL_REPO}#N) link at the end"
            )
            if strict:
                errors.append(f"{where}: bullet {reason}")
            else:
                warnings.append(f"{where}: bullet {reason}; CI rejects it")
            continue
        cited = int(match.group("number"))
        if added and pr_number is not None and cited != pr_number:
            errors.append(
                f"{where}: cites {_INTERNAL_REPO}#{cited}, "
                f"but this pull request is #{pr_number}"
            )
    return Findings(errors, warnings)


def validate_pr_links(
    root: Path,
    base: str,
    *,
    pr_number: int | None,
    strict: bool,
    allow_released_edits: bool = False,
) -> Findings:
    """Check bullets of fragments added or modified since ``base``.

    Unreleased fragments are always checked. With ``allow_released_edits``, a
    fragment the change adds to or edits in a version folder that exists on
    ``base`` is checked too, unless it was moved unchanged. Its bullets cite
    the pull request that made each change, so they need a link but not
    ``pr_number``.
    """
    resolved = _git(root, "rev-parse", "--verify", f"{base}^{{commit}}")
    if resolved.returncode != 0:
        return Findings([], [])
    base_commit = resolved.stdout.strip()
    errors: list[str] = []
    warnings: list[str] = []
    base_versions: dict[str, set[str]] = {}
    for entry in _diff_entries(root, base_commit):
        if entry.status.startswith("D"):
            continue
        classified = _classify(entry.path)
        if classified is None:
            continue
        component, kind, version, _filename = classified
        if kind == "unreleased":
            cited_pr = pr_number
        elif kind == "version" and entry.status != "R100":
            if component not in base_versions:
                base_versions[component] = _base_versions(root, base_commit, component)
            if not allow_released_edits or version not in base_versions[component]:
                continue
            cited_pr = None
        else:
            continue
        path = root / entry.path
        if path.suffix != ".md" or not path.is_file():
            continue
        findings = check_bullet_links(
            entry.path,
            path.read_text(encoding="utf-8"),
            added=entry.status.startswith("A"),
            pr_number=cited_pr,
            strict=strict or pr_number is not None,
        )
        errors.extend(findings.errors)
        warnings.extend(findings.warnings)
    return Findings(errors, warnings)


def _freeze_shipped_sections(
    root: Path, base_commit: str, ignored: dict[str, set[str]]
) -> tuple[list[_ReleasedEdit], list[str]]:
    """Compare shipped ``## <version>`` sections with ``base_commit``, byte for byte.

    Returns the edits to shipped sections, which ``allow_released_edits``
    lifts, then the errors no override lifts: a missing changelog, or a new
    section without its version folder.
    """
    released_edits: list[_ReleasedEdit] = []
    errors: list[str] = []
    for component in discover_components(root):
        name = component.name
        base_text = _show_file(root, base_commit, f"{name}/CHANGELOG.md")
        if base_text is None:
            continue
        work_path = root / name / "CHANGELOG.md"
        if not work_path.is_file():
            errors.append(f"{name}/CHANGELOG.md: missing changelog")
            continue
        work_text = work_path.read_text(encoding="utf-8")
        base_sections = version_sections(base_text)
        work_sections = version_sections(work_text)
        for version, base_section in base_sections.items():
            if version in ignored.get(name, set()):
                continue
            if work_sections.get(version) != base_section:
                released_edits.append(_released_edit(f"{name}/CHANGELOG.md: ## {version}", name))
        for version in work_sections:
            if version in base_sections:
                continue
            folder = root / name / "changelog" / version
            if not folder.is_dir():
                errors.append(
                    f"{name}/CHANGELOG.md: ## {version} is new and needs a "
                    f"{name}/changelog/{version}/ folder moved from unreleased/."
                )
    return released_edits, errors


def path_is_changelog(path: str) -> bool:
    parts = path.split("/")
    return len(parts) >= 2 and parts[1] == "changelog"


def _validate_new_version(
    component: str,
    _version: str,
    entries: list[DiffEntry],
) -> list[str]:
    errors: list[str] = []
    for entry in entries:
        filename = entry.path.split("/")[-1]
        unreleased = f"{component}/changelog/unreleased/{filename}"
        if entry.status == "A" and entry.old_path is None:
            continue
        if entry.status == "R100" and entry.old_path == unreleased:
            continue
        errors.append(
            f"{entry.path}: a new release folder holds fragment files that are added "
            f"or moved unchanged from {component}/changelog/unreleased/."
        )
    return errors


def _undeferred_fragments(root: Path, base_commit: str, component: str, version: str) -> list[str]:
    changelog = root / component / "changelog"
    unreleased = changelog / "unreleased"
    if not unreleased.is_dir():
        return []
    _date, deferred, _errors = read_release_file(changelog / version / ".release")
    on_base = _base_unreleased(root, base_commit, component)
    release_file = f"{component}/changelog/{version}/.release"
    return [
        f"{component}/changelog/unreleased/{path.name}: the new {version} release leaves "
        f"this fragment unreleased without a 'deferred: {path.name}' line in {release_file}; "
        "move it into the release folder or add the line"
        for path in sorted(unreleased.iterdir())
        if path.is_file()
        and path.name in on_base
        and parse_fragment_slug(path.name) is not None
        and path.name not in deferred
    ]


def _upcoming_notes_preserved(
    root: Path,
    base_releases: dict[str, list[LegacySection]],
    frozen: dict[str, set[str]],
) -> list[str]:
    errors: list[str] = []
    for component, releases in base_releases.items():
        upcoming = next((item for item in releases if item.version is None), None)
        if upcoming is None:
            continue
        required: list[str] = []
        for category, lines in upcoming.blocks:
            if category in OMITTED_FROM_UNRELEASED:
                continue
            required.extend(lines)
        if not required:
            continue
        found: list[str] = []
        changelog = root / component / "changelog"
        if changelog.is_dir():
            frozen_versions = frozen.get(component, set())
            for folder in changelog.iterdir():
                if not folder.is_dir() or folder.name in frozen_versions:
                    continue
                if folder.name != "unreleased" and _VERSION_RE.match(folder.name) is None:
                    continue
                for lines in _worktree_bullets(folder).values():
                    found.extend(lines)
        missing = list(required)
        for line in found:
            if line in missing:
                missing.remove(line)
        if missing:
            errors.append(
                f"{component}/CHANGELOG.md: Upcoming Release notes must be kept as "
                f"fragment files under {component}/changelog/. "
                f"Missing: {missing[0]}"
            )
    return errors


def validate(root: Path, base: str | None = None, *, allow_released_edits: bool = False) -> list[str]:
    return validate_with_warnings(root, base, allow_released_edits=allow_released_edits).errors


def validate_with_warnings(
    root: Path, base: str | None = None, *, allow_released_edits: bool = False
) -> Findings:
    errors = validate_tree(root)
    errors.extend(validate_bd_citations(root))
    if base is None:
        return Findings(errors, [])
    against_base = validate_against_base(root, base, allow_released_edits=allow_released_edits)
    return Findings(errors + against_base.errors, against_base.warnings)


def changelog_keeping_released(original: str) -> str:
    """Replace Upcoming Release with the pointer and leave shipped sections in place."""
    match = re.search(r"^## (?:v?\d+\.\d+\.\d+).*$", original, re.M)
    header = "# Changelog\n\n## Upcoming Release\n\n" + _UPCOMING_POINTER + "\n\n"
    if match is None:
        return header.rstrip() + "\n"
    released = original[match.start() :]
    if not released.endswith("\n"):
        released += "\n"
    return header + released


def render_preserving(component: Path, existing: str) -> str:
    """Insert version-folder sections and keep shipped prose that has no folder."""
    changelog = component / "changelog"
    folder_names: list[str] = []
    if changelog.is_dir():
        folder_names = [
            path.name
            for path in changelog.iterdir()
            if path.is_dir() and _VERSION_RE.match(path.name)
        ]
    folder_names.sort(key=version_sort_key, reverse=True)
    lines = [
        "# Changelog",
        "",
        "## Upcoming Release",
        "",
        _UPCOMING_POINTER,
        "",
    ]
    emitted: set[str] = set()
    for version in folder_names:
        lines.append(_rendered_section(changelog / version))
        lines.append("")
        emitted.add(version)
    for version, section in version_sections(existing).items():
        if version in emitted:
            continue
        lines.append(section)
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def render_changelogs(root: Path) -> None:
    """Refresh CHANGELOG.md from version folders without dropping shipped prose."""
    for component in discover_components(root):
        rendered = component / "CHANGELOG.md"
        if not rendered.is_file():
            continue
        existing = rendered.read_text(encoding="utf-8")
        rendered.write_text(render_preserving(component, existing), encoding="utf-8")


def materialize(root: Path) -> list[str]:
    """Move Upcoming Release bullets into unreleased fragments. Refuses to overwrite."""
    errors: list[str] = []
    for component in discover_components(root):
        dest = component / "changelog"
        source = component / "CHANGELOG.md"
        if dest.exists():
            errors.append(f"{dest.relative_to(root)} already exists")
            continue
        if not source.is_file():
            errors.append(f"{source.relative_to(root)}: missing changelog")
            continue
        original = source.read_text(encoding="utf-8")
        releases, parse_errors = parse_legacy(original, str(source.relative_to(root)))
        errors.extend(parse_errors)
        if parse_errors:
            continue
        _write_unreleased(dest, [item for item in releases if item.version is None])
        source.write_text(changelog_keeping_released(original), encoding="utf-8")
    return errors


def _group_bullets(lines: list[str]) -> list[str]:
    """Keep an indented continuation line with the parent bullet above it."""
    grouped: list[str] = []
    current: list[str] = []
    for line in lines:
        if line.startswith("- ") and current:
            grouped.append("\n".join(current))
            current = []
        current.append(line)
    if current:
        grouped.append("\n".join(current))
    return grouped


def _write_unreleased(dest: Path, releases: list[LegacySection]) -> None:
    bullets: list[str] = []
    categories: list[str] = []
    for release in releases:
        for category, lines in release.blocks:
            if category in OMITTED_FROM_UNRELEASED:
                continue
            category = _CATEGORY_ON_MIGRATE.get(category, category)
            for bullet in _group_bullets(lines):
                bullets.append(bullet)
                categories.append(category)
    folder = dest / "unreleased"
    if not bullets:
        folder.mkdir(parents=True, exist_ok=True)
        (folder / ".gitkeep").write_text("", encoding="utf-8")
        return
    for slug, category, bullet in zip(assign_slugs(bullets), categories, bullets):
        folder.mkdir(parents=True, exist_ok=True)
        (folder / f"{slug}.md").write_text(
            fragment_text(category, bullet + "\n"),
            encoding="utf-8",
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--base",
        help="git revision to compare with; its released changelog folders and sections "
        "must not change unless an override allows it",
    )
    parser.add_argument("--root", type=Path, default=Path("."))
    parser.add_argument(
        "--render",
        action="store_true",
        help="refresh CHANGELOG.md from version folders, keeping shipped sections",
    )
    parser.add_argument(
        "--materialize",
        action="store_true",
        help="move Upcoming Release bullets into changelog/unreleased/ fragment files",
    )
    parser.add_argument(
        "--pr-number",
        default=os.environ.get("CHANGELOG_PR_NUMBER") or None,
        help="fragments added since --base must cite this pull request "
        "(default: $CHANGELOG_PR_NUMBER); implies --strict-links",
    )
    parser.add_argument(
        "--strict-links",
        action="store_true",
        default=os.environ.get("CHANGELOG_STRICT_LINKS") == "1",
        help="a missing PR link or #TBD is an error, not a warning "
        "(default: on when $CHANGELOG_STRICT_LINKS is 1)",
    )
    parser.add_argument(
        "--pr-base",
        default=os.environ.get("CHANGELOG_PR_BASE") or None,
        help="git revision the PR link checks diff against, the pull request's own base "
        "(default: $CHANGELOG_PR_BASE, else --base)",
    )
    parser.add_argument(
        "--allow-released-edits",
        action="store_true",
        default=os.environ.get("CHANGELOG_ALLOW_RELEASED_EDITS") == "1",
        help="with --base, allow adding files to, editing, or deleting version folders and "
        "CHANGELOG.md sections that already exist on the base (default: on when "
        "$CHANGELOG_ALLOW_RELEASED_EDITS is 1)",
    )
    args = parser.parse_args(argv)
    if args.pr_number is not None and not str(args.pr_number).isdigit():
        print(f"--pr-number must be a number, got {args.pr_number!r}", file=sys.stderr)
        return 2
    pr_number = int(args.pr_number) if args.pr_number is not None else None
    root = args.root.resolve()
    base = _resolve_base(root, args.base) if args.base is not None else None
    link_base = _resolve_base(root, args.pr_base) if args.pr_base is not None else base
    if args.materialize and args.render:
        print("pass only one of --materialize and --render", file=sys.stderr)
        return 2
    if args.materialize:
        errors = materialize(root)
    elif args.render:
        render_changelogs(root)
        errors = []
    else:
        findings = validate_with_warnings(
            root, base, allow_released_edits=args.allow_released_edits
        )
        errors = findings.errors
        warnings = findings.warnings
        if link_base is not None:
            links = validate_pr_links(
                root,
                link_base,
                pr_number=pr_number,
                strict=args.strict_links,
                allow_released_edits=args.allow_released_edits,
            )
            errors.extend(links.errors)
            warnings.extend(links.warnings)
        for warning in warnings:
            print(f"warning: {warning}", file=sys.stderr)
    for error in errors:
        print(error, file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
