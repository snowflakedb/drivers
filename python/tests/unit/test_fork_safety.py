"""Lazy native core runtime.

Each check runs a script from ``fork_scripts`` in a subprocess: pytest has
already imported the connector, which would hide import-time thread and runtime
state.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading

from collections.abc import Iterator
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest


SCRIPTS_DIR = Path(__file__).parent / "fork_scripts"

needs_fork = pytest.mark.skipif(not hasattr(os, "fork"), reason="os.fork is not available on this platform")
needs_proc = pytest.mark.skipif(not os.path.isdir("/proc/self/task"), reason="needs /proc to count threads")


class _NotFoundHandler(BaseHTTPRequestHandler):
    def _not_found(self) -> None:
        self.send_error(404)

    do_GET = do_POST = _not_found

    def log_message(self, format: str, *args: object) -> None:
        pass


@pytest.fixture
def local_listener_port() -> Iterator[int]:
    server = ThreadingHTTPServer(("127.0.0.1", 0), _NotFoundHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()
        server.server_close()


def _run_script(
    name: str, *args: str, timeout: int = 60, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-W", "ignore", str(SCRIPTS_DIR / name), *args],
        capture_output=True,
        text=True,
        check=False,
        timeout=timeout,
        env={**os.environ, **env} if env else None,
    )


@needs_proc
def test_import_starts_no_tokio_workers() -> None:
    proc = _run_script("import_starts_no_workers.py")

    assert proc.returncode == 0, proc.stderr
    assert proc.stdout.strip() == "0", f"import started tokio workers: {proc.stdout!r}\nstderr: {proc.stderr}"


@needs_proc
def test_config_paths_are_available_at_import_without_starting_the_runtime() -> None:
    proc = _run_script("config_paths_at_import.py")

    assert proc.returncode == 0, proc.stderr
    assert proc.stdout.split() == ["0", "config.toml", "connections.toml", "True"], proc.stdout


@needs_proc
def test_first_core_call_starts_the_runtime() -> None:
    proc = _run_script("first_core_call_starts_runtime.py")

    assert proc.returncode == 0, proc.stderr
    assert proc.stdout.strip() == "True"


@needs_proc
def test_sync_and_async_calls_share_one_runtime() -> None:
    proc = _run_script("sync_and_async_calls.py")

    assert proc.returncode == 0, proc.stderr
    after_sync, after_both = (int(count) for count in proc.stdout.split())
    assert after_sync >= 8, f"TOKIO_WORKER_THREADS was not applied: {proc.stdout!r}"
    assert after_both - after_sync < 8, f"a second runtime was built: {proc.stdout!r}"


@needs_fork
@pytest.mark.parametrize("troubleshooting", [False, True])
def test_child_forked_after_import_builds_its_own_runtime(troubleshooting: bool, tmp_path: Path) -> None:
    env = {"SNOWFLAKE_TROUBLESHOOTING_ENABLED": str(troubleshooting).lower()}
    if troubleshooting:
        env["SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH"] = str(tmp_path)
    proc = _run_script("fork_after_import.py", env=env)

    assert proc.returncode == 0, f"stdout={proc.stdout!r}\nstderr={proc.stderr!r}"
    if troubleshooting:
        log_text = (tmp_path / "sf_driver_troubleshooting.log").read_text()
        assert "parent-pre-fork-log" in log_text, log_text
        assert "child-import-log" in log_text, log_text


def _write_world_readable_config(directory: Path) -> Path:
    config_file = directory / "config.toml"
    config_file.write_text('default_connection_name = "from_config"\n')
    config_file.chmod(0o644)
    return config_file


@needs_fork
def test_config_read_starts_no_runtime_and_child_forked_after_it_works(tmp_path: Path) -> None:
    _write_world_readable_config(tmp_path)

    proc = _run_script("fork_after_config_read.py", str(tmp_path))

    assert proc.returncode == 0, f"stdout={proc.stdout!r}\nstderr={proc.stderr!r}"


def test_concurrent_first_core_calls_all_succeed() -> None:
    proc = _run_script("concurrent_first_calls.py")

    assert proc.returncode == 0, f"stdout={proc.stdout!r}\nstderr={proc.stderr!r}"
    assert proc.stdout.strip() == "ok"


@needs_fork
def test_children_that_grow_their_heap_and_connect_do_not_crash_or_hang_the_parent(local_listener_port: int) -> None:
    proc = _run_script("fork_stress_local_listener.py", str(local_listener_port), timeout=90)

    assert proc.returncode == 0, f"stdout={proc.stdout!r}\nstderr={proc.stderr!r}"
    lines = [json.loads(line) for line in proc.stdout.splitlines()]
    children, summary = lines[:-1], lines[-1]
    assert summary["exit_codes"] == [0, 0], proc.stdout
    assert [child["outcome"] for child in children] == ["raised", "raised"], proc.stdout
    assert len({child["pid"] for child in children} | {summary["parent"]}) == 3, proc.stdout


@needs_fork
def test_forked_child_of_a_process_that_used_the_core_raises_programming_error(tmp_path: Path) -> None:
    proc = _run_script("forked_child_after_core_use.py", str(_write_world_readable_config(tmp_path)))

    assert proc.returncode == 0, f"stdout={proc.stdout!r}\nstderr={proc.stderr!r}"
    lines = proc.stdout.splitlines()
    assert len(lines) == 4, proc.stdout
    assert lines[-1].startswith("parent ok "), proc.stdout
    parent_pid = lines[-1].split()[-1]
    for name, line in zip(("sync", "async", "connect"), lines[:3], strict=True):
        assert line.startswith(f"{name} ProgrammingError True "), proc.stdout
        assert f"first used in process {parent_pid}" in line, line
        assert "fork() has to happen before the connector is used for the first time" in line, line


def test_facades_hold_their_clients_from_construction() -> None:
    from snowflake.connector._internal.api_client.client_api import AsyncCoreDriver, CoreDriver
    from snowflake.connector._internal.protobuf_gen.database_driver_v1_services import (
        AsyncDatabaseDriverClient,
        DatabaseDriverClient,
    )

    assert isinstance(CoreDriver()._client, DatabaseDriverClient)
    assert isinstance(AsyncCoreDriver()._client, AsyncDatabaseDriverClient)
