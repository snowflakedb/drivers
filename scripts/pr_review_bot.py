#!/usr/bin/env python3
"""PR review automation bot.

This script is the orchestration brain behind ``.github/workflows/pr-review-bot.yml``.
It does no HTTP itself — GitHub calls are delegated to the pre-installed
``gh`` CLI (via subprocess) and Slack calls are delegated to
``slackapi/slack-github-action`` in the workflow. The Python here only
classifies state, picks a reviewer, formats messages, and writes a Slack
payload file that the Slack action posts in the next step.

Subcommands
-----------
``assign``
    Pick a random reviewer for a single PR.

    The candidate pool is derived from ``.github/reviewers.yml`` (or
    another path via ``REVIEWERS_PATH``). The file declares a
    ``reviewers`` map of GitHub login -> per-user preferences and a
    ``rules`` map of PR-label -> ``[logins]``; each rule contributes
    its reviewers when the PR carries that label. Reviewers are
    unioned across every matched rule so a PR labeled both ``python``
    and ``odbc`` pools the experts of each domain. When *no* PR label
    matches a rule (e.g. a fresh PR opened before the triage labels
    are applied), the fallback pool is the union of every reviewer
    across every rule — including the reserved :data:`FALLBACK_KEY`
    (``all``) rule's own list. This deliberately spreads unlabeled
    PRs across the whole roster rather than concentrating picks on
    the small ``all`` rule's generalist subset. Labels are read
    straight from the PR payload — no extra API call is required.

    The PR author and any user already requested for review are
    excluded from the pool. If that leaves the *label-matched* pool
    empty (the usual case when a one-person domain rule matches the
    PR author), the pick widens to the full roster so the PR is not
    left unassigned. Per-user Slack opt-outs (``notify`` /
    ``remind``) deliberately do *not* prune the pool — every declared
    reviewer is always assignable; ``notify: false`` only suppresses
    the channel announcement after the GitHub assignment has been
    made (see below). Candidates whose Slack status currently signals
    out-of-office (see :data:`_OOO_STATUS_EMOJIS` /
    :data:`_OOO_TEXT_REGEX`) are dropped before the random pick —
    unless the OOO filter would empty the pool, in which case the
    unfiltered list is used so the PR is never left without a
    reviewer. Status comes from ``users.info`` and requires
    ``SLACK_BOT_TOKEN`` with the ``users:read`` scope (granted
    implicitly by ``users:read.email``); when the token is missing or
    the lookup fails the filter no-ops silently.

    Requests review and adds the user as an assignee via the REST
    endpoints ``POST /pulls/:n/requested_reviewers`` and
    ``POST /issues/:n/assignees`` (we avoid ``gh pr edit`` because its
    GraphQL mutation fails on the deprecated ``projectCards`` field).
    Then, if the picked reviewer's ``notify`` pref is true (the
    default), writes a Slack payload describing the assignment to
    ``$SLACK_PAYLOAD_FILE`` so the next workflow step can post it via
    ``slackapi/slack-github-action``. ``notify: false`` skips just
    that channel post — the GitHub-side review request and assignee
    call have already happened, so the reviewer is still notified by
    GitHub.

    Designed to be run from a ``pull_request_target`` workflow on the
    ``opened`` and ``ready_for_review`` activity types. Drafts are skipped.

``remind``
    Iterate every open non-draft PR in the repository (via ``gh``) and
    write a digest Slack payload listing PRs that are *waiting on a
    reviewer's action* — i.e. no *reviewer* review with state
    ``APPROVED``, ``CHANGES_REQUESTED`` or ``COMMENTED``. A plain
    comment-review from a requested reviewer counts as engagement and
    clears the PR from the digest, so the channel is not re-pinged
    while they are mid-discussion with the author. Reviews from the
    PR author (and from bots) do not count: an author comment-review
    is not a substitute for a reviewer looking at the PR. Each entry
    includes the time elapsed since the *initial* ``review_requested``
    event.

    PRs whose waiting time is below :data:`MIN_WAITING_HOURS` are
    dropped from the digest so freshly-opened or freshly-requested
    PRs don't get pinged before the assignee has a chance to look at
    them. PRs whose waiting timestamp can't be recovered at all are
    always surfaced — better to nudge once than to silently swallow
    a stale PR.

    For each PR in the digest the bot also runs an OOO substitution
    pass (see :func:`_swap_ooo_reviewers`): if a requested reviewer's
    Slack status signals OOO and at least one other human is still
    on the hook, the OOO reviewer is hidden from the post; if *every*
    requested reviewer is OOO, the bot picks a non-OOO substitute
    from the same label-keyed pool the assign path uses, requests
    their review via the GitHub REST API, and retracts the OOO
    requests so they don't keep cluttering the queue when they
    return. PRs where every "actionable" person turned out to be
    OOO and no substitute could be found drop out of the digest.

    After OOO substitution, reviewers with ``remind: false`` in the
    YAML are hidden from each PR's displayed reviewer list (they
    still receive GitHub's own review-request notification — the
    flag only suppresses the recurring Slack ping). PRs whose only
    remaining requested reviewer has opted out of reminder pings
    drop out of the digest entirely.

    Slack caps each Block Kit section at
    :data:`SLACK_MRKDWN_TEXT_LIMIT` characters. When the bullet list
    would exceed that, the digest is split into sequential
    ``chat.postMessage`` payloads (``00.json``, ``01.json``, …) under
    ``$SLACK_PAYLOAD_DIR``, each carrying a ``(i/n)`` heading so the
    channel can tell they belong together.

    Scheduled posts (``GH_EVENT_NAME=schedule``) are suppressed during
    Warsaw quiet hours (``QUIET_HOURS_START``..``QUIET_HOURS_END``,
    i.e. 17:00–07:59 ``Europe/Warsaw``) because nobody on the team
    reads pings overnight. The guard is DST-aware via
    :mod:`zoneinfo`. The workflow cron is already narrowed to UTC
    hours that overlap Warsaw 08:00–16:59 in both CET and CEST so the
    runner is not spun up during dead hours; the Python guard exists
    to catch the DST boundary slots that fall on the edge. Manual
    ``workflow_dispatch`` runs bypass the guard so on-call folks can
    always trigger a digest.

``remind-mirror``
    Same digest idea for the public mirror repository (``MIRROR_REPO``,
    default ``snowflakedb/drivers``). Mirror PRs get their assignee
    from a separate job, so the digest keys off *assignees* rather
    than requested reviewers: it lists open non-draft PRs that have a
    human assignee and no review (``APPROVED``, ``CHANGES_REQUESTED``
    or ``COMMENTED``) from an assignee or a roster member. Waiting time
    counts from the earliest ``assigned`` event for a current assignee
    (reset by a draft conversion) and is subject to
    :data:`MIN_WAITING_HOURS`.

    Assignees are public ``sfc-gh-*`` logins. They are mapped back to
    roster logins in ``.github/reviewers.yml`` (see
    :func:`derive_public_login`) so the Slack mention lookup uses the
    internal commit email and ``remind: false`` is honoured; assignees
    outside the roster are shown as ``@login`` text. Assignees with an
    OOO Slack status are hidden when another assignee is available.
    The pass only reads from the mirror repository and never changes
    assignments. Quiet hours and message chunking match ``remind``.

Required environment variables
------------------------------
``GH_TOKEN`` (or ``GITHUB_TOKEN``)
    Token used by ``gh`` to read PRs, request reviewers, add assignees,
    and read commit metadata. A workflow with ``pull-requests: write``
    and ``issues: write`` permissions is sufficient.

``GH_REPO``
    ``owner/name`` of the repository. Also consumed by the ``gh`` CLI.

``SLACK_CHANNEL``
    Channel name (e.g. ``drivers-review``) or channel ID written into
    the generated Slack payload's ``channel`` field.

``MIRROR_REPO`` (optional, ``remind-mirror`` only)
    ``owner/name`` of the public mirror repository to scan. Defaults
    to ``snowflakedb/drivers``. ``GH_REPO`` stays the repository that
    holds ``.github/reviewers.yml`` and the commit history used to
    resolve Slack users.

``SLACK_PAYLOAD_FILE``
    Path where a single generated ``chat.postMessage`` JSON payload
    should be written (assign mode). The Slack action reads it via
    ``payload-file-path``. If the script decides there is nothing to
    post, the file is not created and the step output ``skip=true``
    is set.

``SLACK_PAYLOAD_DIR``
    Directory where remind mode writes one JSON payload per Slack
    message (``00.json``, ``01.json``, …). Falls back to
    ``$SLACK_PAYLOAD_FILE``'s sibling ``slack_payloads/`` directory
    when unset. Nothing is written when ``skip=true``.

``SLACK_BOT_TOKEN`` (optional but recommended)
    Slack bot token (``xoxb-...``) with the ``users:read.email`` scope.
    When set, the bot calls ``users.lookupByEmail`` once per *distinct*
    reviewer per run to translate their git commit email into a Slack
    user ID, emitting ``<@U…>`` so Slack renders a real channel mention
    that triggers a notification for the reviewer — same UX as typing
    ``@first.last`` manually in ``#drivers-review``. The bot only writes
    via ``chat.postMessage`` to a channel; it never sends DMs.
    ``users.list`` is intentionally *not* called — per-reviewer lookup
    fetches one user's profile at a time instead of leaking the whole
    workspace onto a public runner.

    If the token is not provided or the lookup fails for a given
    reviewer (e.g. they commit with a noreply email or aren't in the
    workspace), the message falls back to plain ``@handle`` text
    derived from their commit author name.

Assign-only environment variables
---------------------------------
``PR_NUMBER``
    Pull request number to operate on.

``REVIEWERS_PATH`` (optional)
    Path to the reviewer-pool YAML file to parse. Defaults to
    ``.github/reviewers.yml``.

Reviewer display names
----------------------
For each reviewer the bot:

1. Fetches their most recent commit in this repo to get both the git
   ``commit.author.name`` (e.g. ``Maxymilian Kowalski``) and the
   ``commit.author.email`` (e.g. ``maxymilian.kowalski@snowflake.com``).
2. If ``SLACK_BOT_TOKEN`` is configured, calls ``users.lookupByEmail``
   with the email and emits ``<@U…>`` on a successful match — this is
   what makes Slack render a real channel mention and notify the
   reviewer. The message itself is always posted in the channel; the
   bot never DMs anyone.
3. Otherwise, shows the commit author name as plain text
   (e.g. ``Maxymilian Kowalski``). This is *not* a clickable mention —
   Slack won't auto-link individual users — but the reviewer is still
   notified by GitHub via the ``review_requested`` API call we make
   immediately before posting, so the Slack text is purely
   informational.
4. As a last resort, falls back to ``@<github-login>`` when the user
   has no commits in the repo.

Email is used only as a lookup key for the Slack ID. It is never
written into any user-visible message.
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import random
import re
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Iterable
from zoneinfo import ZoneInfo

import yaml

logging.basicConfig(level=logging.INFO, format="%(levelname)s: %(message)s")
log = logging.getLogger("pr-review-bot")

DEFAULT_REVIEWERS_PATH = Path(".github/reviewers.yml")

# Default per-reviewer preferences. Both opt-out flags default to True
# so the typical YAML entry is just the login key with a null value.
# Both flags only control the bot's *Slack* behaviour — every declared
# reviewer is always part of the random-pick pool, and being picked
# always triggers the GitHub-side review-request + assignee API call.
#
# ``notify``
#     Post the channel announcement when this user is picked as the
#     initial reviewer for a new PR. ``False`` suppresses that one
#     Slack post; the GitHub assignment still happens.
# ``remind``
#     Appear in the recurring reminder digest for PRs waiting on this
#     user. ``False`` hides the user from those digest entries.
_DEFAULT_PREFS = {"notify": True, "remind": True}

# Review states that mean the reviewer has taken action on the PR.
# ``COMMENTED`` is included so a plain comment-review from a reviewer
# counts the same as an approval or change request: any reviewer
# engagement clears the PR from the reminder digest. This avoids
# re-pinging the channel while a reviewer is mid-discussion with the
# author. Author and bot reviews are ignored — they are not a
# substitute for a reviewer having looked at the PR.
ACTIONED_STATES = {"APPROVED", "CHANGES_REQUESTED", "COMMENTED"}

# Minimum age (hours since the first ``review_requested`` event, or
# since ``created_at`` when no review was requested yet) before a PR
# is allowed into the reminder digest. Freshly-opened PRs need a
# moment to be looked at by the assignee before the bot starts
# pestering the channel about them. PRs whose waiting timestamp can't
# be recovered at all (``waiting_hours is None``) are *not* filtered
# by this threshold — we'd rather surface them than silently swallow
# them.
MIN_WAITING_HOURS = 2.0

# Slack Block Kit ``section`` ``text.text`` must be < 3001 characters or
# ``chat.postMessage`` returns ``invalid_blocks`` and the digest never
# lands. Keep packed bodies at this exact cap (inclusive).
SLACK_MRKDWN_TEXT_LIMIT = 3000

# Scheduled reminder posts are suppressed outside of Warsaw working hours.
# The team is in Europe/Warsaw; nobody reads pings between 17:00 and the
# next morning, and a digest sitting in the channel overnight gets buried
# under whatever lands first thing in the morning instead of catching
# attention. The guard is applied per-run (DST-correct via zoneinfo);
# the schedule cron is also narrowed to UTC hours that *can* fall inside
# this window in either CET or CEST so we don't even spin up the runner
# during dead hours. Manual `workflow_dispatch` runs ignore the guard.
WARSAW_TZ = ZoneInfo("Europe/Warsaw")
QUIET_HOURS_START = 17  # 17:00 Warsaw — first hour we suppress.
QUIET_HOURS_END = 8     # 08:00 Warsaw — first hour we resume.

# Slack status emojis that, when set on a reviewer's profile, signal
# unavailability. Conservative list — extend as the team converges on
# conventions. Lowercased for case-insensitive comparison.
_OOO_STATUS_EMOJIS = frozenset({
    ":palm_tree:",
    ":beach:",
    ":beach_with_umbrella:",
    ":airplane:",
    ":airplane_departure:",
    ":airplane_arriving:",
    ":no_entry_sign:",
    ":zzz:",
    ":hospital:",
    ":face_with_thermometer:",
    ":vacation:",
})

# Free-text patterns that signal OOO when present in a Slack status_text.
# Matched against the lowercased status text with simple word boundaries
# so e.g. "google" does not false-match "ooo". The token "ooo" itself is
# a real-world OOO abbreviation so we accept it standalone.
_OOO_TEXT_REGEX = re.compile(
    r"\b("
    r"ooo|"
    r"out[ -]of[ -]office|"
    r"pto|"
    r"vacation|"
    r"holiday|"
    r"afk|"
    r"away until|"
    r"on leave"
    r")\b",
    re.IGNORECASE,
)


# ---------------------------------------------------------------------------
# gh CLI wrappers
# ---------------------------------------------------------------------------


def _gh(*args: str, check: bool = True) -> str:
    """Invoke ``gh`` with *args* and return stdout.

    Authentication is taken from the standard ``GH_TOKEN`` / ``GITHUB_TOKEN``
    environment variables, the same as any other ``gh`` invocation.
    """
    cmd = ["gh", *args]
    result = subprocess.run(cmd, capture_output=True, text=True)
    if check and result.returncode != 0:
        raise RuntimeError(
            f"`gh {' '.join(args)}` failed (exit {result.returncode}): "
            f"{result.stderr.strip()}"
        )
    return result.stdout


def gh_api_json(path: str, *, paginate: bool = False) -> Any:
    """Run ``gh api <path>`` and return the parsed JSON output.

    ``--paginate`` makes ``gh`` walk the ``Link`` header and concatenate
    JSON arrays into a single array — exactly what we want for the list
    endpoints we hit (PRs, reviews, timeline, commits).
    """
    args = ["api"]
    if paginate:
        args.append("--paginate")
    args.append(path)
    out = _gh(*args).strip()
    if not out:
        return None
    return json.loads(out)


def gh_pr_remove_reviewer(repo: str, pr_number: int, login: str) -> None:
    """Retract a review request from *login* on a PR.

    Used by the reminder pass when it swaps an OOO reviewer for an
    available one — without retracting the original request, GitHub
    would keep showing the OOO person as a pending reviewer and
    Slack would still surface them on the next reminder run.

    Failure is the caller's problem to handle gracefully; the
    typical response is to log and move on (the worst case is a
    benign over-assignment where both the OOO and the substitute
    are requested).
    """
    _gh(
        "api",
        "--method",
        "DELETE",
        f"/repos/{repo}/pulls/{pr_number}/requested_reviewers",
        "-f",
        f"reviewers[]={login}",
    )


def gh_pr_assign(repo: str, pr_number: int, login: str) -> None:
    """Request review and add assignee on a PR via REST endpoints.

    We deliberately avoid ``gh pr edit`` here: its underlying GraphQL
    mutation reads the now-deprecated ``projectCards`` field, which
    causes the call to fail with::

        GraphQL: Projects (classic) is being deprecated ...
        (repository.pullRequest.projectCards)

    on any repo that has migrated to the new Projects experience — even
    when the edit has nothing to do with projects. The REST endpoints
    used below don't go through that mutation and are unaffected.
    """
    _gh(
        "api",
        "--method",
        "POST",
        f"/repos/{repo}/pulls/{pr_number}/requested_reviewers",
        "-f",
        f"reviewers[]={login}",
    )
    _gh(
        "api",
        "--method",
        "POST",
        f"/repos/{repo}/issues/{pr_number}/assignees",
        "-f",
        f"assignees[]={login}",
    )


def gh_pr_remove_reviewer(repo: str, pr_number: int, login: str) -> None:
    """Remove *login* from the requested-reviewers list of *pr_number*.

    Used when the PR author themselves ends up requested as a reviewer
    (e.g. via GitHub's team-based code-owner round-robin or a manual
    request), so the bot can guarantee an author is never one of their
    own reviewers. The REST endpoint is idempotent — a 422 for a user
    who isn't currently requested is silently ignored by ``gh``.
    """
    _gh(
        "api",
        "--method",
        "DELETE",
        f"/repos/{repo}/pulls/{pr_number}/requested_reviewers",
        "-f",
        f"reviewers[]={login}",
    )


# ---------------------------------------------------------------------------
# GitHub data lookups (all via gh CLI)
# ---------------------------------------------------------------------------


def get_pr(repo: str, pr_number: int) -> dict:
    data = gh_api_json(f"/repos/{repo}/pulls/{pr_number}")
    if not isinstance(data, dict):
        raise RuntimeError(f"Unexpected PR payload for #{pr_number}")
    return data


def list_open_prs(repo: str) -> list[dict]:
    return (
        gh_api_json(
            f"/repos/{repo}/pulls?state=open&sort=created&direction=asc&per_page=100",
            paginate=True,
        )
        or []
    )


def list_pr_reviews(repo: str, pr_number: int) -> list[dict]:
    return (
        gh_api_json(
            f"/repos/{repo}/pulls/{pr_number}/reviews?per_page=100", paginate=True
        )
        or []
    )


def first_review_request_time(repo: str, pr_number: int) -> datetime | None:
    """Earliest actionable ``review_requested`` event timestamp, or ``None``.

    If the PR was converted to draft after a review was requested, the
    clock resets — reviewers are not expected to act on draft PRs. Only
    ``review_requested`` events after the most recent ``convert_to_draft``
    are considered. When no ``review_requested`` follows the last draft
    conversion but a ``ready_for_review`` does, that timestamp is returned
    (pending requests from before the draft became active again at that
    point).
    """
    return _earliest_actionable_event_time(
        _pr_timeline(repo, pr_number), "review_requested"
    )


def first_assignment_time(
    repo: str, pr_number: int, assignees: Iterable[str]
) -> datetime | None:
    """Earliest actionable ``assigned`` event for any of *assignees*.

    Same draft-conversion reset as :func:`first_review_request_time`,
    applied to ``assigned`` timeline events whose assignee is one of
    the currently assigned logins (compared case-insensitively).
    """
    wanted = {a.lower() for a in assignees}
    return _earliest_actionable_event_time(
        _pr_timeline(repo, pr_number),
        "assigned",
        accept=lambda ev: ((ev.get("assignee") or {}).get("login") or "").lower()
        in wanted,
    )


def _pr_timeline(repo: str, pr_number: int) -> list[dict]:
    return (
        gh_api_json(
            f"/repos/{repo}/issues/{pr_number}/timeline?per_page=100",
            paginate=True,
        )
        or []
    )


def _earliest_actionable_event_time(
    events: list[dict],
    wanted_event: str,
    accept: Callable[[dict], bool] | None = None,
) -> datetime | None:
    """Earliest *wanted_event* timestamp after the last ``convert_to_draft``.

    *accept* filters *wanted_event* entries. When none survive the
    filter but the PR became ready after a draft phase, the
    ``ready_for_review`` timestamp is returned instead.
    """
    events = sorted(events, key=lambda ev: ev.get("created_at") or "", reverse=True)

    earliest: datetime | None = None
    ready_after_draft: datetime | None = None

    for ev in events:
        event_type = ev.get("event")
        if event_type not in ("convert_to_draft", "ready_for_review", wanted_event):
            continue
        if event_type == wanted_event and accept is not None and not accept(ev):
            continue
        created = ev.get("created_at")
        if not created:
            continue
        try:
            ts = datetime.strptime(created, "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=timezone.utc
            )
        except ValueError:
            continue

        if event_type == "convert_to_draft":
            break
        elif event_type == "ready_for_review":
            ready_after_draft = ts
        else:
            earliest = ts

    return earliest or ready_after_draft


def _is_bot_user(user: dict | None) -> bool:
    """Return True when *user* (a GitHub user payload) is a bot account.

    Used to exclude bot reviewers (Copilot, Dependabot, Renovate, …)
    from anywhere a real person is implied — they should not be
    pinged in Slack, should not gate the "already has reviewers"
    skip in :func:`cmd_assign`, and should not let a bot approval
    count as the PR having been actioned.

    Both signals are checked because they fail in opposite ways:

    * ``user["type"] == "Bot"`` — the canonical API discriminator,
      but older webhook payloads occasionally omit ``type`` on the
      user object inside ``requested_reviewers``.
    * ``login.endswith("[bot]")`` — the rendered convention every GH
      app uses (e.g. ``copilot-pull-request-reviewer[bot]``); always
      present even when ``type`` is missing.
    """
    if not isinstance(user, dict):
        return False
    if user.get("type") == "Bot":
        return True
    login = user.get("login") or ""
    return login.endswith("[bot]")


def github_commit_author(repo: str, login: str) -> tuple[str | None, str | None]:
    """Return ``(name, email)`` from the user's most recent commit in *repo*.

    Both fields come from the git ``Author: Name <email>`` line of the
    user's most recent commit in this repo. ``(None, None)`` is returned
    when the user has no commits here or the API request fails.

    The email is used internally to resolve the user to a Slack ID via
    ``users.lookupByEmail`` (see :func:`slack_lookup_by_email`); it is
    never rendered into messages — the display name comes from the
    ``name`` field.
    """
    try:
        data = gh_api_json(
            f"/repos/{repo}/commits?author={login}&per_page=1"
        )
    except RuntimeError:
        return (None, None)
    if not isinstance(data, list) or not data:
        return (None, None)
    commit = (data[0] or {}).get("commit") or {}
    author = commit.get("author") or {}
    name = (author.get("name") or "").strip() or None
    email = (author.get("email") or "").strip() or None
    return (name, email)


# ---------------------------------------------------------------------------
# Reviewer pool parsing (PR-label keyed)
# ---------------------------------------------------------------------------

# Parsed reviewer pool: ordered list of (label, [logins]) rules.
# ``label`` is the PR-label name the rule applies to. The reserved key
# ``FALLBACK_KEY`` (``"all"``) names the fallback bucket — used when no
# PR label matches any rule. It is deliberately a real-looking label
# (instead of e.g. ``*``) so the rules file reads as a uniform list of
# labels. We assume no PR is ever tagged with ``all``; if one is, that
# rule's reviewers would simply also fire — semantically harmless.
FALLBACK_KEY = "all"
ReviewerRules = list[tuple[str, list[str]]]
# Per-reviewer preferences keyed by lowercased GitHub login. Each value
# is a fully-resolved dict (defaults filled in) mirroring
# :data:`_DEFAULT_PREFS`. Lookups against this map should always go
# through :func:`get_pref` so unknown logins (e.g. listed under a rule
# but not declared under ``reviewers``) gracefully fall back to the
# defaults.
ReviewerPrefs = dict[str, dict[str, bool]]


def _coerce_pref_value(raw: Any, login: str, key: str, source: Path) -> bool:
    """Return a clean ``bool`` for a single pref field, with logging.

    YAML's ``safe_load`` already produces ``True`` / ``False`` for
    canonical booleans, but we keep this helper so the parser is
    forgiving of close-but-wrong values (e.g. the string ``"yes"``)
    while still surfacing a warning when the source file is malformed.
    """
    if isinstance(raw, bool):
        return raw
    if isinstance(raw, str):
        lowered = raw.strip().lower()
        if lowered in {"true", "yes", "on", "1"}:
            return True
        if lowered in {"false", "no", "off", "0"}:
            return False
    log.warning(
        "Ignoring non-boolean value %r for %s.%s in %s; using default %r.",
        raw,
        login,
        key,
        source,
        _DEFAULT_PREFS[key],
    )
    return _DEFAULT_PREFS[key]


def parse_reviewers(
    path: Path = DEFAULT_REVIEWERS_PATH,
) -> tuple[ReviewerRules, ReviewerPrefs]:
    """Parse the bot's YAML reviewer configuration.

    The file has two top-level keys:

    ``reviewers``
        Map of GitHub login -> per-user preference object. The value
        may be ``null`` (use defaults) or a mapping with any of:

        * ``notify`` (bool, default ``True``) — post the assignment
          announcement to the Slack channel when this user is picked
          as the initial reviewer for a new PR. Setting ``False``
          suppresses that one channel post; the GitHub-side review
          request and assignee call still happen, so the user
          remains fully assignable.
        * ``remind`` (bool, default ``True``) — appear in the Slack
          reminder digest for PRs waiting on this user.

    ``rules``
        Map of PR-label name (case-insensitive) -> list of reviewer
        logins. The reserved label :data:`FALLBACK_KEY` (``all``)
        defines the fallback bucket used when no PR label matches any
        rule. Team references (``org/team-slug``) are rejected — the
        bot deliberately avoids the ``read:org`` scope.

    Returns ``(rules, prefs)``. ``rules`` is the ordered
    ``list[tuple[label, [logins]]]`` (file-order preserved for stable
    logging and reproducible random picks); ``prefs`` is a dict
    mapping *lowercased* login -> resolved preference dict with all
    defaults filled in.

    Logins referenced under ``rules`` but missing from ``reviewers``
    are accepted — the lookup falls back to the defaults so the rules
    file still functions even if a freshly-added reviewer hasn't been
    declared yet — but a warning is emitted so the omission gets
    fixed.
    """
    if not path.exists():
        raise FileNotFoundError(f"Reviewers file not found at {path}")

    raw = yaml.safe_load(path.read_text())
    if raw is None:
        raw = {}
    if not isinstance(raw, dict):
        raise ValueError(
            f"{path}: top-level YAML must be a mapping with `reviewers` "
            f"and `rules` keys."
        )

    raw_reviewers = raw.get("reviewers") or {}
    raw_rules = raw.get("rules") or {}
    if not isinstance(raw_reviewers, dict):
        raise ValueError(
            f"{path}: `reviewers` must be a mapping of login -> prefs."
        )
    if not isinstance(raw_rules, dict):
        raise ValueError(
            f"{path}: `rules` must be a mapping of label -> [logins]."
        )

    prefs: ReviewerPrefs = {}
    for login, value in raw_reviewers.items():
        if not isinstance(login, str) or not login:
            log.warning("Ignoring non-string reviewer key %r in %s.", login, path)
            continue
        if "/" in login:
            log.warning(
                "Ignoring team-style reviewer %r in %s; list individual "
                "logins only (the bot avoids the read:org scope).",
                login,
                path,
            )
            continue
        resolved = dict(_DEFAULT_PREFS)
        if value is None:
            pass
        elif isinstance(value, dict):
            for key in _DEFAULT_PREFS:
                if key in value:
                    resolved[key] = _coerce_pref_value(value[key], login, key, path)
            unknown = set(value.keys()) - set(_DEFAULT_PREFS)
            if unknown:
                log.warning(
                    "Ignoring unknown pref key(s) %s for %s in %s.",
                    sorted(unknown),
                    login,
                    path,
                )
        else:
            log.warning(
                "Ignoring non-mapping prefs value for %s in %s: %r",
                login,
                path,
                value,
            )
        prefs[login.lower()] = resolved

    rules: ReviewerRules = []
    for label, owners in raw_rules.items():
        if not isinstance(label, str) or not label:
            log.warning("Ignoring non-string rule label %r in %s.", label, path)
            continue
        if not isinstance(owners, list):
            log.warning(
                "Ignoring rule %r in %s: value must be a list of logins, got %r.",
                label,
                path,
                type(owners).__name__,
            )
            continue
        deduped: list[str] = []
        seen: set[str] = set()
        for handle in owners:
            if not isinstance(handle, str) or not handle:
                log.warning(
                    "Ignoring non-string login %r under rule %r in %s.",
                    handle,
                    label,
                    path,
                )
                continue
            if "/" in handle:
                log.warning(
                    "Ignoring team reference %r under rule %r in %s; "
                    "list individual logins only.",
                    handle,
                    label,
                    path,
                )
                continue
            key = handle.lower()
            if key in seen:
                continue
            seen.add(key)
            if key not in prefs:
                log.warning(
                    "Login %r under rule %r in %s is not declared under "
                    "`reviewers`; using default prefs.",
                    handle,
                    label,
                    path,
                )
            deduped.append(handle)
        rules.append((label, deduped))

    return rules, prefs


def get_pref(prefs: ReviewerPrefs, login: str, key: str) -> bool:
    """Return the *key* preference for *login*, defaulting safely.

    Lookups are case-insensitive on the login. Logins not present in
    *prefs* (e.g. referenced from a rule but never declared under
    ``reviewers``) inherit the defaults from :data:`_DEFAULT_PREFS`.
    """
    return prefs.get(login.lower(), _DEFAULT_PREFS).get(
        key, _DEFAULT_PREFS[key]
    )


def filter_by_pref(
    candidates: Iterable[str], prefs: ReviewerPrefs, key: str
) -> list[str]:
    """Drop reviewers whose *key* preference is False.

    Currently used to honour ``remind: false`` when building the
    reminder digest's displayed reviewer list — opted-out users are
    excluded from the rendered Block Kit message even though they
    remain on the PR's GitHub-side requested-reviewers list. The
    helper is intentionally generic so future per-user Slack opt-outs
    can reuse it. Order from *candidates* is preserved so callers
    that care about determinism still get it.
    """
    return [c for c in candidates if get_pref(prefs, c, key)]


def select_candidates(
    rules: ReviewerRules, labels: Iterable[str]
) -> list[str]:
    """Return the union of reviewers whose rule label is on the PR.

    Matching is case-insensitive. Reviewers from every matched rule
    are unioned (a PR labeled both ``python`` and ``odbc`` pools the
    experts from both rules). When no PR label matches any rule the
    fallback pool is the *union of every reviewer across every rule*
    (including the :data:`FALLBACK_KEY` (``all``) rule's own list).
    Spreading unlabeled PRs across the whole roster avoids
    over-concentrating picks on the small ``all`` rule's explicit
    list — historically a 2-person generalist bucket that drew far
    more than its share of assignments on freshly-opened PRs.

    The returned list preserves rules-file order, so the downstream
    random pick depends only on the RNG, not on dict iteration order.
    Returns an empty list only when the rules file itself is empty.
    """
    label_set = {(l or "").lower() for l in labels if l}

    selected: list[str] = []
    seen: set[str] = set()
    has_match = False

    for key, owners in rules:
        if key == FALLBACK_KEY:
            continue
        if key.lower() not in label_set:
            continue
        has_match = True
        for login in owners:
            k = login.lower()
            if k in seen:
                continue
            seen.add(k)
            selected.append(login)

    if has_match:
        return selected

    return all_reviewers(rules)


def all_reviewers(rules: ReviewerRules) -> list[str]:
    """Return every unique reviewer login across all rules.

    Used by :func:`select_candidates` as the fallback pool when no PR
    label matches any rule, and by :func:`_swap_ooo_reviewers` to
    widen the substitute pool when every domain expert is OOO. The
    :data:`FALLBACK_KEY` (``all``) rule's reviewers are included too —
    they are treated as regular roster members in the union rather
    than as a privileged generalist subset. Order matches the
    rules-file order; duplicates across rules are collapsed.
    """
    flat: list[str] = []
    seen: set[str] = set()
    for _label, owners in rules:
        for handle in owners:
            key = handle.lower()
            if key in seen:
                continue
            seen.add(key)
            flat.append(handle)
    return flat


# ---------------------------------------------------------------------------
# Reviewer display-name lookup
# ---------------------------------------------------------------------------


# Emails that will never resolve in Slack — skip the network call.
_NORESOLVE_EMAIL_SUFFIXES = (
    "@users.noreply.github.com",
    "@noreply.github.com",
)


def slack_lookup_by_email(email: str, token: str) -> str | None:
    """Return the Slack user ID for *email* via ``users.lookupByEmail``.

    Used to translate a reviewer's git commit email to their Slack ID
    so we can emit a real ``<@U…>`` mention. We deliberately do *not*
    call ``users.list`` — fetching every workspace member onto a public
    runner just to identify 1–3 reviewers would be both wasteful and a
    PII exposure issue.

    Returns ``None`` on any failure (missing token, network error,
    ``users_not_found``, etc.) so the caller can fall back to plain
    ``@handle`` text. ``users_not_found`` is logged at INFO since it is
    the expected outcome for noreply / external committers; other Slack
    errors are logged at WARNING so misconfiguration (e.g. missing
    ``users:read.email`` scope) is visible.

    The Slack endpoint is invoked via ``curl`` (always present on the
    GitHub Actions runner) to stay consistent with our subprocess-based
    ``gh`` usage; no extra Python HTTP client is introduced.
    """
    if not email or not token:
        return None
    lowered = email.lower()
    if any(lowered.endswith(suffix) for suffix in _NORESOLVE_EMAIL_SUFFIXES):
        log.info("Skipping Slack lookup for noreply email %s.", email)
        return None

    try:
        result = subprocess.run(
            [
                "curl",
                "-sS",
                "--max-time",
                "10",
                "-G",
                "https://slack.com/api/users.lookupByEmail",
                "--data-urlencode",
                f"email={email}",
                "-H",
                f"Authorization: Bearer {token}",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
    except FileNotFoundError as e:
        log.warning("curl not available, cannot resolve %s: %s", email, e)
        return None

    if result.returncode != 0:
        log.warning(
            "users.lookupByEmail curl failed (exit %d): %s",
            result.returncode,
            result.stderr.strip(),
        )
        return None

    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError:
        log.warning(
            "users.lookupByEmail returned non-JSON for %s: %r",
            email,
            result.stdout[:200],
        )
        return None

    if not data.get("ok"):
        err = data.get("error", "unknown")
        if err == "users_not_found":
            log.info(
                "No Slack workspace member with email %s; will render as "
                "plain @handle text.",
                email,
            )
        else:
            log.warning(
                "users.lookupByEmail error for %s: %s (check the "
                "users:read.email scope on SLACK_BOT_TOKEN).",
                email,
                err,
            )
        return None

    return ((data.get("user") or {}).get("id")) or None


def slack_user_status(uid: str, token: str) -> dict | None:
    """Return ``{emoji, text, expiration}`` for *uid* via ``users.info``.

    Used to decide whether a reviewer is currently out of office. Reads
    only ``profile.status_emoji`` / ``profile.status_text`` /
    ``profile.status_expiration`` from the response — no other profile
    fields are inspected.

    Requires the ``users:read`` scope on the bot token. Slack grants
    ``users:read`` implicitly when ``users:read.email`` is granted, so
    no scope change is needed beyond what the assign + reminder paths
    already require. ``None`` is returned on any failure (network,
    auth, parse, ``user_not_found``) so the caller can gracefully
    skip OOO filtering instead of crashing.
    """
    if not uid or not token:
        return None
    try:
        result = subprocess.run(
            [
                "curl",
                "-sS",
                "--max-time",
                "10",
                "-G",
                "https://slack.com/api/users.info",
                "--data-urlencode",
                f"user={uid}",
                "-H",
                f"Authorization: Bearer {token}",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
    except FileNotFoundError as e:
        log.warning("curl not available, cannot fetch status for %s: %s", uid, e)
        return None

    if result.returncode != 0:
        log.warning(
            "users.info curl failed (exit %d): %s",
            result.returncode,
            result.stderr.strip(),
        )
        return None

    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError:
        log.warning(
            "users.info returned non-JSON for %s: %r",
            uid,
            result.stdout[:200],
        )
        return None

    if not data.get("ok"):
        err = data.get("error", "unknown")
        log.info(
            "users.info error for %s: %s (OOO filter will treat as available).",
            uid,
            err,
        )
        return None

    profile = (data.get("user") or {}).get("profile") or {}
    return {
        "emoji": (profile.get("status_emoji") or "").strip(),
        "text": (profile.get("status_text") or "").strip(),
        "expiration": int(profile.get("status_expiration") or 0),
    }


def _is_ooo(status: dict | None, now_ts: float | None = None) -> bool:
    """Return True when a Slack status indicates the user is OOO.

    ``status`` is the dict returned by :func:`slack_user_status`
    (``None`` if the lookup failed — treated as "available").

    A status is considered OOO when its emoji is in
    ``_OOO_STATUS_EMOJIS`` *or* its text matches ``_OOO_TEXT_REGEX``,
    AND the status hasn't expired yet (``status_expiration == 0`` or
    in the future).
    """
    if not status:
        return False
    expiration = status.get("expiration") or 0
    if expiration:
        if now_ts is None:
            now_ts = datetime.now(timezone.utc).timestamp()
        if expiration < now_ts:
            return False
    emoji = (status.get("emoji") or "").lower()
    if emoji in _OOO_STATUS_EMOJIS:
        return True
    text = status.get("text") or ""
    if text and _OOO_TEXT_REGEX.search(text):
        return True
    return False


class ReviewerDisplay:
    """Cache GitHub login -> Slack mention string + OOO state.

    Resolution order, per reviewer:

    1. Fetch the user's most recent commit in this repo to get their
       ``commit.author.name`` and ``commit.author.email``.
    2. If a Slack bot token is configured, call ``users.lookupByEmail``
       with that email. On a match, return ``<@U…>`` so Slack renders a
       real channel mention that notifies the reviewer (the message is
       posted in the channel — the bot never sends DMs). Also fetch
       ``users.info`` for the same user and check for an OOO status
       (see :func:`_is_ooo`); the result is cached so each reviewer is
       only checked once per workflow run.
    3. Otherwise (no token, no email, lookup failed, or
       ``users_not_found``), fall back to the plain commit author name
       (e.g. ``Maxymilian Kowalski``). This is *not* a clickable mention
       — it's purely informational — but reads better than a synthetic
       ``@first.last`` handle that Slack would not auto-resolve anyway.
    4. If we have no commit author name either, fall back to
       ``@<github-login>``.

    Step (2) is best-effort and only touches Slack once per *distinct*
    reviewer per run (results are cached). The bot does not call
    ``users.list``.
    """

    def __init__(
        self,
        repo: str | None,
        slack_token: str | None = None,
        login_aliases: dict[str, str] | None = None,
    ) -> None:
        self._repo = repo
        self._slack_token = slack_token
        # Lowercased login -> login whose commits in *repo* identify the
        # same person (e.g. a public-mirror login -> internal login).
        self._aliases = {k.lower(): v for k, v in (login_aliases or {}).items()}
        # login -> {"mention": str, "ooo": bool, "ooo_emoji": str | None}
        self._cache: dict[str, dict] = {}

    def _resolve(self, login: str) -> dict:
        if not login:
            return {"mention": "", "ooo": False, "ooo_emoji": None}
        cached = self._cache.get(login)
        if cached is not None:
            return cached

        commit_name: str | None = None
        commit_email: str | None = None
        if self._repo:
            commit_name, commit_email = github_commit_author(
                self._repo, self._aliases.get(login.lower(), login)
            )

        mention: str | None = None
        ooo = False
        ooo_emoji: str | None = None

        if commit_email and self._slack_token:
            slack_uid = slack_lookup_by_email(commit_email, self._slack_token)
            if slack_uid:
                mention = f"<@{slack_uid}>"
                log.info(
                    "Resolved %s -> <@%s> via users.lookupByEmail (%s).",
                    login,
                    slack_uid,
                    commit_email,
                )
                status = slack_user_status(slack_uid, self._slack_token)
                if _is_ooo(status):
                    ooo = True
                    ooo_emoji = (status or {}).get("emoji") or None
                    log.info(
                        "Reviewer %s is OOO (emoji=%r, text=%r).",
                        login,
                        (status or {}).get("emoji", ""),
                        (status or {}).get("text", ""),
                    )

        if mention is None:
            if commit_name:
                reason = (
                    "no Slack lookup match"
                    if self._slack_token
                    else "SLACK_BOT_TOKEN not set"
                )
                log.info(
                    "Slack mention unavailable for %s (%s); using commit "
                    "author name %r.",
                    login,
                    reason,
                    commit_name,
                )
                mention = commit_name
            else:
                mention = f"@{login}"
                log.info(
                    "No commit author name for %s in %s; falling back to GitHub login.",
                    login,
                    self._repo,
                )

        entry = {"mention": mention, "ooo": ooo, "ooo_emoji": ooo_emoji}
        self._cache[login] = entry
        return entry

    def name(self, login: str) -> str:
        return self._resolve(login)["mention"]

    def is_ooo(self, login: str) -> bool:
        return bool(self._resolve(login)["ooo"])

    def ooo_emoji(self, login: str) -> str | None:
        return self._resolve(login)["ooo_emoji"]


# ---------------------------------------------------------------------------
# Workflow output / Slack payload helpers
# ---------------------------------------------------------------------------


def set_gh_output(name: str, value: str) -> None:
    """Append a ``key<<EOF...EOF`` block to the step's ``$GITHUB_OUTPUT``.

    No-op outside Actions (``$GITHUB_OUTPUT`` unset).
    """
    out = os.environ.get("GITHUB_OUTPUT")
    if not out:
        return
    delim = "EOF_PR_REVIEW_BOT"
    with open(out, "a") as f:
        f.write(f"{name}<<{delim}\n{value}\n{delim}\n")


def write_slack_payload(
    path: Path,
    channel: str,
    text: str,
    blocks: list[dict] | None = None,
) -> None:
    """Write a ``chat.postMessage`` payload to *path*.

    *text* is always set — Slack uses it as the fallback in notifications
    and screen readers. *blocks*, when given, drives the in-channel
    layout via Block Kit and is the preferred way to format multi-line
    messages with sections, dividers and context elements.

    ``link_names`` is kept on so that ``@channel`` / ``@here`` and any
    workspace user groups (e.g. ``@drivers-warsaw``) are auto-resolved
    in the fallback text. Individual users cannot be mentioned by
    ``@first.last`` — Slack requires ``<@U…>`` for that — so the
    handles we emit (e.g. ``@maxymilian.kowalski``) render as plain
    text. GitHub already notifies the reviewer via the API call.
    """
    payload: dict[str, Any] = {
        "channel": channel,
        "text": text,
        "link_names": True,
        "unfurl_links": False,
        "unfurl_media": False,
    }
    if blocks:
        payload["blocks"] = blocks
    path.write_text(json.dumps(payload))


def _slack_runtime() -> tuple[str | None, Path | None]:
    """Return ``(channel, payload_file)`` from the environment."""
    channel = os.environ.get("SLACK_CHANNEL", "").strip() or None
    payload = os.environ.get("SLACK_PAYLOAD_FILE", "").strip() or None
    return (channel, Path(payload) if payload else None)


# ---------------------------------------------------------------------------
# Subcommand: assign
# ---------------------------------------------------------------------------


def _pick_reviewer(
    candidates: Iterable[str], excluded: Iterable[str]
) -> str | None:
    excluded_lower = {u.lower() for u in excluded}
    pool = [c for c in candidates if c.lower() not in excluded_lower]
    if not pool:
        return None
    return random.choice(pool)


def _filter_ooo(
    candidates: list[str], names: ReviewerDisplay
) -> list[str]:
    """Drop candidates whose Slack status currently signals OOO.

    Falls back to the unfiltered pool when *every* candidate appears
    OOO (or status lookups failed) so a PR is never left unassigned.
    Cheap on repeat calls — ``ReviewerDisplay`` caches per login.
    """
    available = [c for c in candidates if not names.is_ooo(c)]
    if not available:
        log.info(
            "All %d candidate(s) appear OOO or Slack status unavailable; "
            "falling back to the full pool so the PR isn't left unassigned.",
            len(candidates),
        )
        return list(candidates)
    skipped = [c for c in candidates if names.is_ooo(c)]
    if skipped:
        log.info(
            "OOO filter dropped %d candidate(s): %s",
            len(skipped),
            ", ".join(skipped),
        )
    return available


def _pick_assign_reviewer(
    candidates: list[str],
    full_pool: list[str],
    excluded: Iterable[str],
    names: ReviewerDisplay,
) -> str | None:
    """Pick from *candidates*, widening to *full_pool* if needed.

    The label-matched pool is preferred. If every remaining candidate
    is the PR author or already requested, a naive pick returns
    ``None`` and leaves the PR unassigned — which is what happens
    when a one-person domain rule (e.g. ``transport``) matches the
    PR author. Falling back to the full roster matches the OOO
    filter's "never leave unassigned" contract.
    """
    excluded_list = list(excluded)
    reviewer = _pick_reviewer(_filter_ooo(candidates, names), excluded_list)
    if reviewer:
        return reviewer
    # Unlabeled PRs already use the full roster; don't retry it.
    if candidates == full_pool:
        return None
    log.info(
        "No eligible reviewer in the label-matched pool after excluding "
        "%s; falling back to the full reviewer roster.",
        ", ".join(excluded_list) or "(none)",
    )
    return _pick_reviewer(_filter_ooo(full_pool, names), excluded_list)


def _skip_assign(reason: str) -> int:
    log.info("%s", reason)
    set_gh_output("skip", "true")
    return 0


def _format_pr_change_stats(pr: dict) -> str:
    """Return a compact ``+N/-M`` line-change summary from a PR payload."""
    additions = pr.get("additions")
    deletions = pr.get("deletions")
    if additions is None and deletions is None:
        return ""
    return f"+{additions or 0}/-{deletions or 0}"


def cmd_assign(args: argparse.Namespace) -> int:
    repo = os.environ["GH_REPO"]
    pr_number_env = os.environ.get("PR_NUMBER", "").strip()
    if not pr_number_env:
        log.error("PR_NUMBER is required for assign mode")
        return 2
    pr_number = int(pr_number_env)
    reviewers_path = Path(
        os.environ.get("REVIEWERS_PATH") or DEFAULT_REVIEWERS_PATH
    )
    channel, payload_file = _slack_runtime()

    pr = get_pr(repo, pr_number)
    if pr.get("draft"):
        return _skip_assign(f"PR #{pr_number} is a draft; skipping assignment.")
    if pr.get("state") != "open":
        return _skip_assign(
            f"PR #{pr_number} is not open (state={pr.get('state')}); skipping."
        )

    author = pr["user"]["login"]
    title = pr["title"]
    html_url = pr["html_url"]

    # `requested_reviewers` can pick up entries we don't want gating the
    # skip-or-assign decision:
    #
    # 1. The PR author themselves. GitHub's team-based code-owner
    #    round-robin (CODEOWNERS points at @snowflakedb/snow-drivers-warsaw)
    #    can pick the author, and a human can also request them manually;
    #    in both cases we strip them and call DELETE so the GH UI matches.
    # 2. Bot reviewers (Copilot, Dependabot, …) that get attached
    #    automatically. They are not people, so a Copilot-only review
    #    request must not block this job from picking a human.
    requested_objs = [
        u for u in pr.get("requested_reviewers", []) or [] if isinstance(u, dict)
    ]
    all_requested_logins = [u["login"] for u in requested_objs if u.get("login")]
    if any(u.lower() == author.lower() for u in all_requested_logins):
        log.warning(
            "PR #%d had its own author (%s) listed as a requested reviewer; "
            "removing.",
            pr_number,
            author,
        )
        try:
            gh_pr_remove_reviewer(repo, pr_number, author)
        except RuntimeError as e:
            log.warning("Failed to remove author from reviewers: %s", e)
    bot_reviewers = [u["login"] for u in requested_objs if _is_bot_user(u)]
    if bot_reviewers:
        log.info(
            "Ignoring %d bot reviewer(s) on PR #%d: %s",
            len(bot_reviewers),
            pr_number,
            ", ".join(bot_reviewers),
        )
    already_requested = [
        u["login"]
        for u in requested_objs
        if not _is_bot_user(u) and u["login"].lower() != author.lower()
    ]

    log.info("Reading reviewer pool from %s ...", reviewers_path)
    try:
        rules, prefs = parse_reviewers(reviewers_path)
    except FileNotFoundError as e:
        log.error("%s. Aborting assign.", e)
        return 1

    # The display/OOO resolver is shared by both branches below: the
    # random-pick branch passes it to ``_pick_assign_reviewer`` to
    # pre-filter candidates by Slack status, and both branches reuse it
    # to render the picked reviewer's Slack mention. Per-login lookups
    # are cached, so the later mention lookup doesn't re-hit Slack.
    names = ReviewerDisplay(
        repo=repo,
        slack_token=os.environ.get("SLACK_BOT_TOKEN") or None,
    )

    if already_requested:
        # A human reviewer is already on the PR. Rather than skipping,
        # the bot reuses the existing reviewer: it reconciles the GitHub
        # state (a PR's requested-reviewers and assignees are independent
        # lists, so the reviewer can be present on one and missing from
        # the other) via the idempotent ``gh_pr_assign`` below, and still
        # announces the PR in the channel. Only the first requested
        # reviewer is reused; any others keep their existing GitHub review
        # request and are left untouched.
        reviewer = already_requested[0]
        log.info(
            "PR #%d already has reviewer(s) requested (%s); reusing %s.",
            pr_number,
            ", ".join(already_requested),
            reviewer,
        )
    else:
        full_pool = all_reviewers(rules)
        log.info(
            "%s defines %d rule(s) covering %d unique reviewer(s).",
            reviewers_path,
            len(rules),
            len(full_pool),
        )
        if not full_pool:
            log.warning(
                "No individual @logins found in %s. Add reviewers explicitly to "
                "enable auto-assign.",
                reviewers_path,
            )
            set_gh_output("skip", "true")
            return 0

        # Label-based narrowing: prefer the experts whose rule label is on
        # this PR. Labels live on the PR payload we already fetched, so no
        # extra API call is needed. When no rule matches, ``select_candidates``
        # already returns the union of every reviewer across every rule so
        # unlabeled PRs are spread across the whole roster rather than
        # concentrated on the ``all`` rule's tiny generalist list.
        pr_labels = [
            (lbl.get("name") or "").strip()
            for lbl in pr.get("labels", []) or []
            if isinstance(lbl, dict)
        ]
        pr_labels = [lbl for lbl in pr_labels if lbl]
        log.info(
            "PR #%d carries %d label(s): %s",
            pr_number,
            len(pr_labels),
            ", ".join(pr_labels) if pr_labels else "(none)",
        )
        candidates = select_candidates(rules, pr_labels)
        if not candidates:
            # Defensive: only happens if the rules file is empty, which
            # the ``full_pool`` check above would already have caught.
            log.warning(
                "No candidates from %s for labels %s; falling back to the full pool.",
                reviewers_path,
                pr_labels or "(none)",
            )
            candidates = full_pool
        log.info(
            "Candidate pool for PR #%d (%d): %s",
            pr_number,
            len(candidates),
            ", ".join(candidates),
        )

        # Note: per-reviewer opt-outs (`notify`, `remind`) intentionally
        # do NOT prune the candidate pool here. Every declared reviewer
        # is always assignable; the opt-outs only suppress the
        # corresponding Slack pings (see the post-pick `notify` check
        # below for assign mode, and the digest filter in `cmd_remind`
        # for the reminder pass). `_pick_assign_reviewer` widens to the
        # full roster when the label-matched pool is empty after
        # excluding the author (one-person domain rule vs. PR author).
        reviewer = _pick_assign_reviewer(
            candidates,
            full_pool,
            excluded=[author, *already_requested],
            names=names,
        )
        if not reviewer:
            return _skip_assign(
                f"No eligible reviewer found in {reviewers_path} (author={author})."
            )
        log.info("Selected reviewer: %s (author %s excluded)", reviewer, author)

    gh_pr_assign(repo, pr_number, reviewer)
    log.info(
        "Requested review and added assignee %s on #%d.",
        reviewer,
        pr_number,
    )

    # Per-reviewer opt-out: a reviewer can set ``notify: false`` in
    # .github/reviewers.yml to suppress the channel announcement when
    # they're picked as the initial reviewer. The GitHub assignment
    # has already happened above, so they still get GitHub's native
    # review-request notification — only the Slack channel post is
    # skipped.
    if not get_pref(prefs, reviewer, "notify"):
        log.info(
            "Reviewer %s opted out of initial Slack notification "
            "(notify: false); skipping channel post for PR #%d.",
            reviewer,
            pr_number,
        )
        set_gh_output("skip", "true")
        return 0

    if not (channel and payload_file):
        log.info(
            "SLACK_CHANNEL / SLACK_PAYLOAD_FILE not set; skipping Slack payload."
        )
        set_gh_output("skip", "true")
        return 0

    reviewer_display = names.name(reviewer)
    change_stats = _format_pr_change_stats(pr)
    stats_suffix = f" `{change_stats}`" if change_stats else ""
    safe_title = _escape_slack_mrkdwn(title)
    fallback = (
        f"New PR ready for review: #{pr_number} — {safe_title}{stats_suffix} "
        f"(by @{author}, reviewer {reviewer_display})"
    )
    blocks: list[dict] = [
        {
            "type": "section",
            "text": {
                "type": "mrkdwn",
                "text": ":eyes: *New PR ready for review*",
            },
        },
        {
            "type": "section",
            "text": {
                "type": "mrkdwn",
                "text": (
                    f"{_slack_pr_link(html_url, pr_number, title)}"
                    f"{stats_suffix}"
                ),
            },
        },
        {
            "type": "context",
            "elements": [
                {
                    "type": "mrkdwn",
                    "text": (
                        f"Author: `@{author}`   ·   "
                        f"Reviewer: {reviewer_display}"
                    ),
                }
            ],
        },
    ]
    write_slack_payload(payload_file, channel, fallback, blocks=blocks)
    log.info("Wrote Slack payload to %s", payload_file)
    set_gh_output("skip", "false")
    return 0


# ---------------------------------------------------------------------------
# Subcommand: remind
# ---------------------------------------------------------------------------


def _latest_review_state_per_user(
    reviews: list[dict],
    *,
    ignore_logins: Iterable[str] = (),
) -> dict[str, str]:
    """Return ``{login: latest_review_state}`` per reviewer.

    All non-``PENDING`` review states count as the user having acted on
    the PR (see :data:`ACTIONED_STATES`, which now includes
    ``COMMENTED``). A later ``COMMENTED`` does not overwrite an earlier
    ``APPROVED`` / ``CHANGES_REQUESTED`` so the more specific signal is
    preserved for any future caller that distinguishes between them; a
    later ``DISMISSED`` does overwrite — dismissed approvals are
    treated as "no action taken".

    Bot reviews are ignored entirely: a Copilot approval or comment
    must not count as a human having actioned the PR. Logins in
    *ignore_logins* (the PR author, compared case-insensitively) are
    skipped for the same reason — an author comment-review is not a
    reviewer having looked at the PR.
    """
    ignored = {login.lower() for login in ignore_logins if login}
    by_user: dict[str, str] = {}
    for rv in reviews:
        user_obj = rv.get("user") or {}
        if _is_bot_user(user_obj):
            continue
        user = user_obj.get("login")
        if user and user.lower() in ignored:
            continue
        state = rv.get("state")
        if not user or not state:
            continue
        if state == "PENDING":
            continue
        if state == "DISMISSED":
            by_user[user] = "DISMISSED"
            continue
        existing = by_user.get(user)
        if existing in ACTIONED_STATES and state == "COMMENTED":
            continue
        by_user[user] = state
    return by_user


def _classify_pr_for_reminder(
    pr: dict,
    reviews: list[dict],
    first_request_time: datetime | None = None,
    now: datetime | None = None,
) -> dict | None:
    author_login = ((pr.get("user") or {}).get("login") or "").lower()
    states = _latest_review_state_per_user(
        reviews, ignore_logins=(author_login,)
    )
    if any(s in ACTIONED_STATES for s in states.values()):
        return None

    # Strip would-be reviewers from the displayed list:
    #
    # 1. The PR author themselves — a misfired ``requested_reviewers``
    #    entry from GitHub's team round-robin should never surface
    #    them as someone we're waiting on.
    # 2. Bot reviewers (Copilot, Dependabot, …) — not people; naming
    #    them in a Slack nudge confuses the channel.
    requested_users = sorted(
        {
            u["login"]
            for u in pr.get("requested_reviewers", []) or []
            if isinstance(u, dict)
            and u.get("login")
            and not _is_bot_user(u)
            and u["login"].lower() != author_login
        }
    )

    if not requested_users:
        return None

    if now is None:
        now = datetime.now(timezone.utc)

    waiting_since = first_request_time
    waiting_source = "review_requested"
    if waiting_since is None:
        created = pr.get("created_at")
        if created:
            try:
                waiting_since = datetime.strptime(
                    created, "%Y-%m-%dT%H:%M:%SZ"
                ).replace(tzinfo=timezone.utc)
                waiting_source = "pr_created"
            except ValueError:
                waiting_since = None

    waiting_hours: float | None = None
    if waiting_since is not None:
        waiting_hours = max(
            0.0, (now - waiting_since).total_seconds() / 3600.0
        )

    # Suppress fresh-PR noise: a PR that was just opened or just had a
    # reviewer requested doesn't need a Slack ping yet — the assignee
    # has not had a chance to even look at it. PRs whose waiting
    # timestamp couldn't be recovered (None) fall through deliberately
    # so we never accidentally swallow a stale PR just because its
    # history was malformed.
    if waiting_hours is not None and waiting_hours < MIN_WAITING_HOURS:
        return None

    return {
        "number": pr["number"],
        "title": pr["title"],
        "author": pr["user"]["login"],
        "url": pr["html_url"],
        "updated_at": pr.get("updated_at", ""),
        "requested": requested_users,
        "waiting_hours": waiting_hours,
        "waiting_source": waiting_source if waiting_hours is not None else None,
    }


def _format_waiting(entry: dict) -> str:
    hours = entry.get("waiting_hours")
    if hours is None:
        return ""
    total_minutes = int(round(hours * 60))
    days, rem_minutes = divmod(total_minutes, 24 * 60)
    rem_hours = rem_minutes // 60
    if days > 0:
        human = f"{days}d {rem_hours}h" if rem_hours else f"{days}d"
    elif rem_hours > 0:
        human = f"{rem_hours}h"
    else:
        human = "<1h"
    if entry.get("waiting_source") == "pr_created":
        return f"waiting {human} (no review requested yet)"
    return f"waiting {human} since review requested"


def _format_waiting_compact(entry: dict) -> str:
    """Single-token waiting time for the bullet-list reminder digest.

    Examples: ``"2d"``, ``"5h"``, ``"<1h"``. Returns ``""`` when the
    entry has no usable waiting timestamp.
    """
    hours = entry.get("waiting_hours")
    if hours is None:
        return ""
    total_minutes = int(round(hours * 60))
    days = total_minutes // (24 * 60)
    if days >= 1:
        return f"{days}d"
    rem_hours = total_minutes // 60
    if rem_hours >= 1:
        return f"{rem_hours}h"
    return "<1h"


REVIEWER_REMINDER_LABEL = "PR(s) waiting on a reviewer"
MIRROR_REMINDER_LABEL = "public mirror PR(s) waiting on an assignee"


def _reminder_fallback_text(
    awaiting: list[dict], label: str = REVIEWER_REMINDER_LABEL
) -> str:
    """Plain-text summary used as the Slack notification fallback."""
    return f"{len(awaiting)} {label}"


def _is_warsaw_quiet_hours(now: datetime | None = None) -> bool:
    """Return True when *now* falls in the Warsaw 17:00–07:59 quiet window.

    DST-correct: the comparison is done after converting to
    ``Europe/Warsaw``, so a UTC 06:00 fires from a cron entry resolves
    to 07:00 in winter (suppressed) and 08:00 in summer (allowed).

    Args:
        now: Override the wall clock. Defaults to ``datetime.now(timezone.utc)``;
            the override exists for testability.
    """
    if now is None:
        now = datetime.now(timezone.utc)
    warsaw_hour = now.astimezone(WARSAW_TZ).hour
    return warsaw_hour >= QUIET_HOURS_START or warsaw_hour < QUIET_HOURS_END


def _swap_ooo_reviewers(
    repo: str,
    pr: dict,
    entry: dict,
    names: ReviewerDisplay,
    rules: ReviewerRules,
) -> None:
    """Replace OOO requested reviewers with a fresh non-OOO pick.

    Run during the reminder pass after :func:`_classify_pr_for_reminder`
    has produced *entry*. Mutates ``entry["requested"]`` so the Slack
    digest reflects the post-swap state. Three branches:

    1. No requested reviewer is OOO — nothing to do.
    2. *Some* requested reviewers are OOO but at least one is not —
       the PR is already covered by an available human, so we only
       hide the OOO ones from the displayed list. No GitHub state
       change; the OOO reviewer will see the request when they
       return.
    3. *All* requested reviewers are OOO — pick a non-OOO substitute
       from the same domain pool (labels + ``all`` fallback, same as
       the assign path) excluding the author and anyone already
       requested. Add them via ``gh_pr_assign`` and retract the OOO
       requests via ``gh_pr_remove_reviewer``. The Slack digest then
       shows only the substitute. Per-reviewer Slack opt-outs
       (``notify`` / ``remind``) deliberately do not prune this pool
       — every declared reviewer is assignable and the opt-outs only
       affect downstream Slack pings.

    If no non-OOO substitute exists in case (3) the OOO reviewers are
    left as-is and the digest falls back to displaying them with OOO
    markers (so the channel can manually triage).

    Sequencing of API calls is "ADD then DELETE" so a partial failure
    leaves the PR over-assigned rather than under-assigned.
    """
    requested = list(entry.get("requested") or [])
    if not requested:
        return

    ooo = [u for u in requested if names.is_ooo(u)]
    if not ooo:
        return

    available = [u for u in requested if not names.is_ooo(u)]
    if available:
        # PR is already covered by a non-OOO human. Just hide the
        # OOO reviewers from the displayed list — no need to touch
        # GitHub state.
        log.info(
            "PR #%d: %d/%d requested reviewer(s) OOO (%s); hiding from digest, "
            "%s already on the hook.",
            pr["number"],
            len(ooo),
            len(requested),
            ", ".join(ooo),
            ", ".join(available),
        )
        entry["requested"] = available
        return

    # Every requested human is OOO. Find a substitute via the same
    # label-keyed selection cmd_assign uses, but with a wider safety
    # net: if every domain expert is also OOO, widen to the full
    # reviewer roster so the PR can at least get a generalist
    # reviewing it instead of waiting for the OOO domain experts to
    # return. This is *strict* OOO filtering — unlike the assign
    # path's :func:`_filter_ooo` we never fall back to OOO candidates,
    # because swapping one OOO reviewer for another is pointless.
    pr_labels = [
        (lbl.get("name") or "").strip()
        for lbl in pr.get("labels") or []
        if isinstance(lbl, dict)
    ]
    pr_labels = [lbl for lbl in pr_labels if lbl]
    author = (pr.get("user") or {}).get("login") or ""
    excluded = {u.lower() for u in requested} | {author.lower()}

    def _available(candidates: list[str]) -> list[str]:
        return [
            c for c in candidates
            if c.lower() not in excluded and not names.is_ooo(c)
        ]

    pool = _available(select_candidates(rules, pr_labels) or all_reviewers(rules))
    widened = False
    if not pool:
        # Domain pool exhausted; widen to every listed reviewer.
        wider = all_reviewers(rules)
        pool = _available(wider)
        widened = bool(pool)

    if not pool:
        log.info(
            "PR #%d: all %d requested reviewer(s) OOO (%s) and no non-OOO "
            "substitute anywhere in the roster; leaving as-is.",
            pr["number"],
            len(requested),
            ", ".join(requested),
        )
        return

    if widened:
        log.info(
            "PR #%d: every domain expert for labels %s is OOO; widening to "
            "the full reviewer roster for the substitute pick.",
            pr["number"],
            pr_labels or "(none)",
        )

    replacement = random.choice(pool)

    # ADD first so a partial failure (DELETE fails) leaves an
    # over-assigned PR rather than an unreviewed one.
    try:
        gh_pr_assign(repo, pr["number"], replacement)
    except RuntimeError as e:
        log.warning(
            "PR #%d: failed to assign OOO-substitute %s: %s",
            pr["number"],
            replacement,
            e,
        )
        return
    log.info(
        "PR #%d: assigned %s in place of OOO reviewer(s) %s.",
        pr["number"],
        replacement,
        ", ".join(ooo),
    )
    for ooo_login in ooo:
        try:
            gh_pr_remove_reviewer(repo, pr["number"], ooo_login)
        except RuntimeError as e:
            log.warning(
                "PR #%d: failed to retract OOO reviewer %s (benign — both will "
                "show as requested on GH): %s",
                pr["number"],
                ooo_login,
                e,
            )

    entry["requested"] = [replacement]


def _decorate_reviewer(names: ReviewerDisplay, login: str) -> str:
    """Render a reviewer mention, appending an OOO marker when applicable.

    Uses the reviewer's own Slack status emoji when one is configured
    (so a `:palm_tree:` user shows up as ``<@U…> :palm_tree:``); falls
    back to ``:zzz:`` when the OOO heuristic matched on status_text but
    no emoji was set. Non-OOO reviewers render unchanged.

    Plain-text labels (commit names, ``@handle`` fallbacks) are
    mrkdwn-escaped. Real ``<@U…>`` mentions are left intact so Slack
    still notifies. Status emoji is only rendered when it matches the
    known OOO allowlist — anything else becomes ``:zzz:``.
    """
    label = names.name(login)
    if not _SLACK_USER_MENTION_RE.fullmatch(label):
        label = _escape_slack_mrkdwn(label)
    if not names.is_ooo(login):
        return label
    emoji = (names.ooo_emoji(login) or ":zzz:").lower()
    if emoji not in _OOO_STATUS_EMOJIS:
        emoji = ":zzz:"
    return f"{label} {emoji}"


_SLACK_USER_MENTION_RE = re.compile(r"^<@[A-Z0-9]+>$")


def _escape_slack_mrkdwn(text: str) -> str:
    """Escape Slack mrkdwn metacharacters in untrusted text.

    Slack treats ``&``, ``<``, and ``>`` specially (links, mentions,
    broadcasts such as ``<!channel>``). Ampersand is replaced first so
    we do not double-escape the entities. ``|`` splits ``<url|label>``
    links, so it is replaced with a solidus rather than left raw.
    """
    return (
        text.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace("|", "/")
    )


def _slack_pr_link(url: str, number: int, title: str) -> str:
    """Build a Slack mrkdwn link whose href and label cannot inject markup."""
    href = _escape_slack_mrkdwn(str(url))
    label = f"#{number} — {_escape_slack_mrkdwn(str(title))}"
    return f"<{href}|{label}>"


def _format_reminder_line(pr: dict, names: ReviewerDisplay) -> str:
    """One digest bullet: ``• <url|#n — title> — reviewer(s) — waiting``."""
    people = pr["requested"]
    people_str = (
        ", ".join(_decorate_reviewer(names, u) for u in people)
        if people
        else "_no reviewer_"
    )
    waiting = _format_waiting_compact(pr)
    parts = [
        _slack_pr_link(pr["url"], pr["number"], pr["title"]),
        people_str,
    ]
    if waiting:
        parts.append(waiting)
    return "• " + " — ".join(parts)


def _truncate_mrkdwn(text: str, limit: int = SLACK_MRKDWN_TEXT_LIMIT) -> str:
    """Fit *text* into a Slack section body, appending an ellipsis if cut."""
    if len(text) <= limit:
        return text
    if limit <= 1:
        return text[:limit]
    return text[: limit - 1] + "…"


def _chunk_text_lines(
    lines: list[str], limit: int = SLACK_MRKDWN_TEXT_LIMIT
) -> list[list[str]]:
    """Pack *lines* into groups whose joined text is at most *limit* chars.

    Each line is truncated to *limit* first so a single enormous title
    cannot produce an unsplittable chunk. Newlines between lines count
    toward the limit.
    """
    chunks: list[list[str]] = []
    current: list[str] = []
    size = 0
    for raw in lines:
        line = _truncate_mrkdwn(raw, limit)
        extra = len(line) + (1 if current else 0)
        if current and size + extra > limit:
            chunks.append(current)
            current = [line]
            size = len(line)
            continue
        current.append(line)
        size += extra
    if current:
        chunks.append(current)
    return chunks


def _reminder_heading(
    total: int, part: int, parts: int, label: str = REVIEWER_REMINDER_LABEL
) -> str:
    heading = f":alarm_clock: *{total} {label}*"
    if parts > 1:
        heading += f" ({part}/{parts})"
    return heading


def _reminder_messages(
    awaiting: list[dict],
    names: ReviewerDisplay,
    label: str = REVIEWER_REMINDER_LABEL,
) -> list[tuple[str, list[dict]]]:
    """Split *awaiting* into Slack messages that fit Block Kit limits.

    Returns ``[(fallback_text, blocks), ...]`` in waiting-time order.
    """
    lines = [_format_reminder_line(pr, names) for pr in awaiting]
    chunks = _chunk_text_lines(lines)
    total = len(awaiting)
    parts = len(chunks) or 1
    messages: list[tuple[str, list[dict]]] = []
    for i, chunk in enumerate(chunks, start=1):
        heading = _reminder_heading(total, i, parts, label)
        blocks = [
            {
                "type": "section",
                "text": {"type": "mrkdwn", "text": heading},
            },
            {
                "type": "section",
                "text": {"type": "mrkdwn", "text": "\n".join(chunk)},
            },
        ]
        fallback = _reminder_fallback_text(awaiting, label)
        if parts > 1:
            fallback = f"{fallback} ({i}/{parts})"
        messages.append((fallback, blocks))
    return messages


def write_reminder_payloads(
    directory: Path,
    channel: str,
    awaiting: list[dict],
    names: ReviewerDisplay,
    label: str = REVIEWER_REMINDER_LABEL,
) -> list[str]:
    """Write one ``chat.postMessage`` JSON file per digest chunk.

    Returns the written filenames (``00.json``, …) in post order so the
    workflow matrix can feed them to slack-github-action.
    """
    directory.mkdir(parents=True, exist_ok=True)
    for old in directory.glob("*.json"):
        old.unlink()
    messages = _reminder_messages(awaiting, names, label)
    written: list[str] = []
    for i, (text, blocks) in enumerate(messages):
        name = f"{i:02d}.json"
        write_slack_payload(directory / name, channel, text, blocks=blocks)
        written.append(name)
    return written


def _remind_payload_dir() -> Path | None:
    raw_dir = os.environ.get("SLACK_PAYLOAD_DIR", "").strip()
    if raw_dir:
        return Path(raw_dir)
    raw_file = os.environ.get("SLACK_PAYLOAD_FILE", "").strip()
    if raw_file:
        return Path(raw_file).parent / "slack_payloads"
    return None


def _skip_remind(reason: str) -> int:
    """Mark the remind job as a no-op post and return success.

    Always writes ``payloads`` as ``[]`` so ``fromJson`` in the
    ``remind-post`` matrix never sees an empty string if GitHub
    evaluates the strategy before the job-level ``if``.
    """
    log.info("%s", reason)
    set_gh_output("skip", "true")
    set_gh_output("payloads", "[]")
    return 0


def cmd_remind(args: argparse.Namespace) -> int:
    repo = os.environ["GH_REPO"]
    channel = os.environ.get("SLACK_CHANNEL", "").strip() or None
    payload_dir = _remind_payload_dir()
    if not (channel and payload_dir):
        log.error(
            "SLACK_CHANNEL and SLACK_PAYLOAD_DIR (or SLACK_PAYLOAD_FILE) "
            "are required for remind mode"
        )
        return 2

    # Suppress scheduled posts during Warsaw quiet hours (17:00–07:59).
    # The cron is already narrowed to UTC hours that fall inside the
    # working window in both CET and CEST, but DST shifts can drag a
    # tick into the boundary (e.g. UTC 06 in winter = Warsaw 07); the
    # guard here is the precise, DST-aware filter. Manual
    # `workflow_dispatch` runs bypass the check so on-call folks can
    # always poke the bot.
    event_name = os.environ.get("GH_EVENT_NAME", "").strip()
    if event_name == "schedule" and _is_warsaw_quiet_hours():
        return _skip_remind(
            "Current Warsaw time is in the quiet window "
            f"({QUIET_HOURS_START}:00–{QUIET_HOURS_END}:00); "
            "skipping scheduled reminder."
        )

    # Load the reviewer rules early so the OOO-swap pass below can
    # consult them. Missing/empty file disables swapping (we still
    # post the reminder; OOO reviewers just stay in the digest with
    # their markers). Per-reviewer prefs are also loaded here so the
    # ``remind: false`` opt-out can be honoured before display.
    reviewers_path = Path(
        os.environ.get("REVIEWERS_PATH") or DEFAULT_REVIEWERS_PATH
    )
    try:
        rules, prefs = parse_reviewers(reviewers_path)
    except FileNotFoundError:
        log.warning(
            "Reviewers file not found at %s; OOO substitution disabled.",
            reviewers_path,
        )
        rules = []
        prefs = {}

    log.info("Listing open PRs in %s ...", repo)
    prs = list_open_prs(repo)
    log.info("Found %d open PR(s).", len(prs))

    now = datetime.now(timezone.utc)
    awaiting: list[dict] = []
    # We hold on to the raw PR payload alongside each classified entry
    # so the OOO-swap pass can read labels / author without a second
    # /pulls/:n round trip.
    pr_by_number: dict[int, dict] = {}
    for pr in prs:
        if pr.get("draft"):
            continue
        reviews = list_pr_reviews(repo, pr["number"])
        first_request = first_review_request_time(repo, pr["number"])
        entry = _classify_pr_for_reminder(pr, reviews, first_request, now=now)
        if entry is not None:
            awaiting.append(entry)
            pr_by_number[entry["number"]] = pr

    if not awaiting:
        return _skip_remind("No PRs need a reminder; not writing Slack payload.")

    awaiting.sort(
        key=lambda p: (p.get("waiting_hours") is None, -(p.get("waiting_hours") or 0.0))
    )
    names = ReviewerDisplay(
        repo=repo,
        slack_token=os.environ.get("SLACK_BOT_TOKEN") or None,
    )

    # For every PR in the digest, try to replace OOO requested
    # reviewers with an available substitute. Mutates each entry's
    # ``requested`` so the Slack message reflects the post-swap state.
    # Disabled when the rules file is empty.
    if rules:
        for entry in awaiting:
            _swap_ooo_reviewers(
                repo, pr_by_number[entry["number"]], entry, names, rules
            )
        # Re-filter: an entry whose only humans were OOO and that the
        # swap couldn't find a substitute for may now have no one left
        # to remind. Drop those.
        awaiting = [e for e in awaiting if e.get("requested")]
        if not awaiting:
            return _skip_remind(
                "All PRs were covered after the OOO-swap pass (nothing "
                "actionable left for humans); not writing Slack payload."
            )

    # Honour per-reviewer ``remind: false`` opt-outs: hide those users
    # from each entry's displayed reviewer list. PRs whose only
    # remaining requested reviewer opted out of digest pings drop out
    # of the digest entirely — the user is expected to track those
    # PRs through GitHub directly. The OOO swap above already saw the
    # full list (so a remind-opted-out reviewer can still keep a PR
    # from being marked "uncovered" and triggering an OOO substitute
    # pick).
    if prefs:
        for entry in awaiting:
            visible = filter_by_pref(entry.get("requested") or [], prefs, "remind")
            hidden = [
                u for u in (entry.get("requested") or []) if u not in visible
            ]
            if hidden:
                log.info(
                    "PR #%d: hiding %d reviewer(s) opted out of digest pings: %s",
                    entry["number"],
                    len(hidden),
                    ", ".join(hidden),
                )
            entry["requested"] = visible
        awaiting = [e for e in awaiting if e.get("requested")]
        if not awaiting:
            return _skip_remind(
                "Every PR's remaining reviewers have opted out of digest "
                "pings; not writing Slack payload."
            )

    payload_files = write_reminder_payloads(
        payload_dir, channel, awaiting, names
    )
    log.info(
        "Wrote reminder digest for %d PR(s) as %d Slack message(s) under %s",
        len(awaiting),
        len(payload_files),
        payload_dir,
    )
    set_gh_output("skip", "false")
    set_gh_output("payloads", json.dumps(payload_files))
    return 0


# ---------------------------------------------------------------------------
# Subcommand: remind-mirror
# ---------------------------------------------------------------------------

DEFAULT_MIRROR_REPO = "snowflakedb/drivers"

# Internal EMU logins carry the ``_snow`` suffix; the matching public
# login is ``sfc-gh-<first initial><last name>``. Entries here cover
# people whose public login does not follow that pattern. The mirror
# assignment job applies the same derivation, so the two must agree.
_EMU_SUFFIX = "_snow"
PUBLIC_LOGIN_OVERRIDES: dict[str, str] = {}


def derive_public_login(internal: str) -> str | None:
    """Map an internal ``first-last_snow`` login to its public login."""
    override = PUBLIC_LOGIN_OVERRIDES.get(internal.lower())
    if override:
        return override
    if not internal.lower().endswith(_EMU_SUFFIX):
        return None
    parts = [
        p for p in internal[: -len(_EMU_SUFFIX)].lower().split("-") if p
    ]
    if len(parts) < 2:
        return None
    return f"sfc-gh-{parts[0][0]}{parts[-1]}"


def public_login_aliases(rules: ReviewerRules) -> dict[str, str]:
    """Return ``{public login (lowercase): internal login}`` for the roster."""
    aliases: dict[str, str] = {}
    for internal in all_reviewers(rules):
        public = derive_public_login(internal)
        if public:
            aliases[public.lower()] = internal
    return aliases


def _human_assignees(pr: dict) -> list[str]:
    """Sorted non-bot, non-author assignee logins of a PR payload."""
    author = ((pr.get("user") or {}).get("login") or "").lower()
    return sorted(
        {
            u["login"]
            for u in pr.get("assignees") or []
            if isinstance(u, dict)
            and u.get("login")
            and not _is_bot_user(u)
            and u["login"].lower() != author
        }
    )


def _classify_mirror_pr_for_reminder(
    pr: dict,
    reviews: list[dict],
    assigned_time_fn: Callable[[list[str]], datetime | None],
    roster_logins: Iterable[str],
    now: datetime | None = None,
) -> dict | None:
    """Return a digest entry for a public PR whose assignees have not acted.

    A review counts as engagement only when it comes from an assignee or
    from someone on the roster (*roster_logins*, lowercased public
    logins): contributors reviewing each other's PRs do not clear the
    reminder. ``assigned_time_fn`` is called with the assignee logins
    only for PRs that still need a reminder, so PRs that already have
    an action skip the timeline request.
    """
    assignees = _human_assignees(pr)
    if not assignees:
        return None

    author_login = ((pr.get("user") or {}).get("login") or "").lower()
    actors = {a.lower() for a in assignees} | {r.lower() for r in roster_logins}
    states = _latest_review_state_per_user(
        reviews, ignore_logins=(author_login,)
    )
    if any(
        user.lower() in actors and state in ACTIONED_STATES
        for user, state in states.items()
    ):
        return None

    if now is None:
        now = datetime.now(timezone.utc)

    waiting_since = assigned_time_fn(assignees)
    waiting_source = "assigned"
    if waiting_since is None:
        created = pr.get("created_at")
        if created:
            try:
                waiting_since = datetime.strptime(
                    created, "%Y-%m-%dT%H:%M:%SZ"
                ).replace(tzinfo=timezone.utc)
                waiting_source = "pr_created"
            except ValueError:
                waiting_since = None

    waiting_hours: float | None = None
    if waiting_since is not None:
        waiting_hours = max(
            0.0, (now - waiting_since).total_seconds() / 3600.0
        )
    if waiting_hours is not None and waiting_hours < MIN_WAITING_HOURS:
        return None

    return {
        "number": pr["number"],
        "title": pr["title"],
        "author": pr["user"]["login"],
        "url": pr["html_url"],
        "updated_at": pr.get("updated_at", ""),
        "requested": assignees,
        "waiting_hours": waiting_hours,
        "waiting_source": waiting_source if waiting_hours is not None else None,
    }


def _hide_ooo_assignees(entry: dict, names: ReviewerDisplay) -> None:
    """Drop OOO assignees from *entry* when someone else is still available.

    When every assignee is OOO the entry is left untouched so the
    digest shows them with their OOO marker. The mirror reminder holds
    no write access to the public repository, so it cannot reassign.
    """
    requested = list(entry.get("requested") or [])
    available = [u for u in requested if not names.is_ooo(u)]
    if available and len(available) < len(requested):
        log.info(
            "PR #%d: hiding OOO assignee(s) %s; %s still on the hook.",
            entry["number"],
            ", ".join(u for u in requested if u not in available),
            ", ".join(available),
        )
        entry["requested"] = available


def cmd_remind_mirror(args: argparse.Namespace) -> int:
    repo = os.environ["GH_REPO"]
    mirror_repo = (
        os.environ.get("MIRROR_REPO", "").strip() or DEFAULT_MIRROR_REPO
    )
    channel = os.environ.get("SLACK_CHANNEL", "").strip() or None
    payload_dir = _remind_payload_dir()
    if not (channel and payload_dir):
        log.error(
            "SLACK_CHANNEL and SLACK_PAYLOAD_DIR (or SLACK_PAYLOAD_FILE) "
            "are required for remind-mirror mode"
        )
        return 2

    event_name = os.environ.get("GH_EVENT_NAME", "").strip()
    if event_name == "schedule" and _is_warsaw_quiet_hours():
        return _skip_remind(
            "Current Warsaw time is in the quiet window "
            f"({QUIET_HOURS_START}:00–{QUIET_HOURS_END}:00); "
            "skipping scheduled reminder."
        )

    reviewers_path = Path(
        os.environ.get("REVIEWERS_PATH") or DEFAULT_REVIEWERS_PATH
    )
    try:
        rules, prefs = parse_reviewers(reviewers_path)
    except FileNotFoundError:
        log.warning(
            "Reviewers file not found at %s; assignees cannot be mapped to "
            "Slack users.",
            reviewers_path,
        )
        rules, prefs = [], {}
    aliases = public_login_aliases(rules)

    log.info("Listing open PRs in %s ...", mirror_repo)
    prs = list_open_prs(mirror_repo)
    log.info("Found %d open PR(s).", len(prs))

    now = datetime.now(timezone.utc)
    awaiting: list[dict] = []
    for pr in prs:
        if pr.get("draft") or not _human_assignees(pr):
            continue
        number = pr["number"]
        entry = _classify_mirror_pr_for_reminder(
            pr,
            list_pr_reviews(mirror_repo, number),
            lambda assignees, n=number: first_assignment_time(
                mirror_repo, n, assignees
            ),
            aliases.keys(),
            now=now,
        )
        if entry is not None:
            awaiting.append(entry)

    if not awaiting:
        return _skip_remind("No mirror PRs need a reminder; not writing Slack payload.")

    awaiting.sort(
        key=lambda p: (p.get("waiting_hours") is None, -(p.get("waiting_hours") or 0.0))
    )
    names = ReviewerDisplay(
        repo=repo,
        slack_token=os.environ.get("SLACK_BOT_TOKEN") or None,
        login_aliases=aliases,
    )

    for entry in awaiting:
        _hide_ooo_assignees(entry, names)

    # ``remind: false`` is keyed by internal login; assignees without a
    # roster entry have no preference and stay visible.
    for entry in awaiting:
        visible = [
            u
            for u in entry["requested"]
            if u.lower() not in aliases
            or get_pref(prefs, aliases[u.lower()], "remind")
        ]
        hidden = [u for u in entry["requested"] if u not in visible]
        if hidden:
            log.info(
                "PR #%d: hiding %d assignee(s) opted out of digest pings: %s",
                entry["number"],
                len(hidden),
                ", ".join(hidden),
            )
        entry["requested"] = visible
    awaiting = [e for e in awaiting if e["requested"]]
    if not awaiting:
        return _skip_remind(
            "Every mirror PR's assignees have opted out of digest pings; "
            "not writing Slack payload."
        )

    payload_files = write_reminder_payloads(
        payload_dir, channel, awaiting, names, label=MIRROR_REMINDER_LABEL
    )
    log.info(
        "Wrote mirror reminder digest for %d PR(s) as %d Slack message(s) under %s",
        len(awaiting),
        len(payload_files),
        payload_dir,
    )
    set_gh_output("skip", "false")
    set_gh_output("payloads", json.dumps(payload_files))
    return 0


# ---------------------------------------------------------------------------
# CLI plumbing
# ---------------------------------------------------------------------------


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("assign", help="Assign a random reviewer to one PR")
    sub.add_parser("remind", help="Build a reminder digest payload")
    sub.add_parser(
        "remind-mirror",
        help="Build a reminder digest for assignees of public mirror PRs",
    )
    args = parser.parse_args(argv)

    if args.cmd == "assign":
        return cmd_assign(args)
    if args.cmd == "remind":
        return cmd_remind(args)
    if args.cmd == "remind-mirror":
        return cmd_remind_mirror(args)
    parser.error(f"Unknown command: {args.cmd}")
    return 2


if __name__ == "__main__":
    sys.exit(main())
