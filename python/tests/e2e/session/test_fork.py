"""Python-specific E2E tests for use of the connector across ``fork()``.

Each test runs a script in a new interpreter, so nothing the pytest process
imported can hide import-time state. They live in a separate file because they
have no shared Gherkin scenario.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

from pathlib import Path
from typing import Any

import pytest

from tests.connector_factory import create_connection_with_adapter


SCRIPTS_DIR = Path(__file__).parent / "fork_scripts"
SCRIPT_TIMEOUT_SECONDS = 240

needs_fork = pytest.mark.skipif(not hasattr(os, "fork"), reason="os.fork is not available on this platform")


class _ParameterCapture:
    def __init__(self) -> None:
        self.parameters: dict[str, Any] = {}

    def connect(self, **kwargs: Any) -> None:
        self.parameters = kwargs


@pytest.fixture
def parameters_file(tmp_path: Path) -> Path:
    capture = _ParameterCapture()
    create_connection_with_adapter(capture)  # type: ignore[arg-type]
    path = tmp_path / "connection_parameters.json"
    path.write_text(json.dumps(capture.parameters))
    path.chmod(0o600)
    return path


def _run_script(name: str, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-W", "ignore", str(SCRIPTS_DIR / name), *args],
        capture_output=True,
        text=True,
        timeout=SCRIPT_TIMEOUT_SECONDS,
        check=False,
    )


@needs_fork
@pytest.mark.skip_reference(reason="Fork handling belongs to the universal driver's native core")
@pytest.mark.timeout(300)
def test_children_forked_after_import_can_connect_and_query(parameters_file: Path) -> None:
    # Given the connector is imported in a process that has not used it yet
    # When the process forks twice and each child connects and runs a query
    result = _run_script("connect_in_forked_children.py", str(parameters_file))

    # Then both children return the query result
    assert result.returncode == 0, f"stdout: {result.stdout}\nstderr: {result.stderr}"
    lines = [json.loads(line) for line in result.stdout.splitlines()]
    children, summary = lines[:-1], lines[-1]
    assert summary["exit_codes"] == [0, 0], result.stdout
    assert [child["value"] for child in children] == ["I'm a fork"] * 2, result.stdout
    assert len({child["pid"] for child in children} | {summary["parent"]}) == 3, result.stdout


@needs_fork
@pytest.mark.skip_reference(reason="Fork handling belongs to the universal driver's native core")
@pytest.mark.timeout(300)
def test_children_forked_after_config_read_can_connect_and_query(parameters_file: Path) -> None:
    # Given the connector has read config.toml in a process that has not connected
    # When the process forks twice and each child connects and runs a query
    result = _run_script("connect_in_forked_children_after_config_read.py", str(parameters_file))

    # Then both children return the query result
    assert result.returncode == 0, f"stdout: {result.stdout}\nstderr: {result.stderr}"
    lines = [json.loads(line) for line in result.stdout.splitlines()]
    children, summary = lines[:-1], lines[-1]
    assert summary["exit_codes"] == [0, 0], result.stdout
    assert [child["value"] for child in children] == ["I'm a fork"] * 2, result.stdout


@needs_fork
@pytest.mark.skip_reference(reason="Fork handling belongs to the universal driver's native core")
@pytest.mark.timeout(300)
def test_connect_in_a_child_forked_after_the_parent_connected_raises_programming_error(parameters_file: Path) -> None:
    # Given the connector has been used to connect and query in the parent process
    # When the parent forks and the child tries to connect again
    result = _run_script("connect_after_fork.py", str(parameters_file))

    # Then the child gets a ProgrammingError that names the parent and says when to fork
    assert result.returncode == 0, f"stdout: {result.stdout}\nstderr: {result.stderr}"
    child, parent = (json.loads(line) for line in result.stdout.splitlines())
    assert (child["module"], child["type"]) == ("snowflake.connector.errors", "ProgrammingError"), result.stdout
    assert f"first used in process {parent['parent']}" in child["message"], result.stdout
    assert "fork() has to happen before the connector is used for the first time" in child["message"], result.stdout

    # And the parent keeps working
    assert (parent["before"], parent["after"], parent["child_exit_code"]) == (1, 2, 0), result.stdout
