#!/usr/bin/env python3
import json
import os
import sys
from pathlib import Path

import generate_matrix


COMPARE_CELL = "ubuntu-x64-aws-py3.13-test-native-arrow"


def artifact_name(row, nightly=False):
    parts = [row["os"], row["py"], row["hatch_env"], row["cloud_provider"]]
    if row.get("result_format"):
        parts.append(row["result_format"])
    prefix = "coverage-nightly-python-" if nightly else "coverage-python-"
    return prefix + "-".join(parts)


def coverage_baseline(rows, nightly):
    return rows if nightly else generate_matrix.filter_active(rows, "pr")


def coverage_plan(active_rows, all_rows, nightly=False):
    baseline = coverage_baseline(all_rows, nightly)
    active = {row["name"]: row for row in active_rows}
    eligible = bool(baseline) and all(
        active.get(row["name"]) == row for row in baseline
    )
    artifacts = sorted(artifact_name(row, nightly) for row in baseline)
    if len(set(artifacts)) != len(artifacts):
        raise ValueError("Python coverage artifact names must be unique")
    return eligible, artifacts


def main():
    active = json.loads(os.environ["ACTIVE_MATRIX"])
    rows = generate_matrix.generate(generate_matrix.MODELS_DIR / "python.py", "python")
    eligible, artifacts = coverage_plan(active, rows)
    if eligible:
        Path(sys.argv[1]).write_text(json.dumps({"artifacts": artifacts}) + "\n")
    print("eligible=" + str(eligible).lower())
    nightly_eligible, nightly_artifacts = coverage_plan(active, rows, nightly=True)
    nightly_eligible = (
        nightly_eligible
        and os.environ.get("GITHUB_EVENT_NAME") in ("schedule", "workflow_dispatch")
        and os.environ.get("GITHUB_REF") == "refs/heads/main"
    )
    if nightly_eligible:
        Path(sys.argv[2]).write_text(
            json.dumps({"artifacts": nightly_artifacts}) + "\n"
        )
    print("nightly-eligible=" + str(nightly_eligible).lower())

    # Eligible coverage plans require their complete baseline. The comparison
    # also downloads the fixed universal result by name.
    selectors = os.environ.get("SNOWFLAKE_SKIP_CELLS")
    if selectors and not nightly_eligible:
        skip = set(selectors.split(","))
        required = {COMPARE_CELL}
        if eligible:
            required.update(row["name"] for row in coverage_baseline(rows, nightly=False))
        active = [
            row for row in active
            if row["name"] in required or f"python-{row['name']}" not in skip
        ]
    print("matrix=" + json.dumps(active))
    # Nightly-level runs include release runs, which publish python-sdist.
    # Otherwise only rows without a wheel_artifact install the sdist.
    needs_sdist = os.environ.get("NIGHTLY_LEVEL") == "true" or any(
        not row.get("wheel_artifact") for row in active
    )
    print("needs-sdist=" + str(needs_sdist).lower())

    print("targets=" + json.dumps(generate_matrix.python_build_targets(active)))


if __name__ == "__main__":
    main()
