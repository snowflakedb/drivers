"""Stored-procedure handler that runs a pytest selection inside Snowflake.

``run_stored_proc.py`` imports this file and a zip of ``tests/`` into the
procedure. The connector and snowpark under test are the ones the sandbox
installed from the procedure's packages, so nothing here replaces them; the
handler only extracts the tests and runs pytest.

Nothing here imports ``snowflake.*`` at module level.
"""

from __future__ import annotations

import contextlib
import os
import platform
import shutil
import sys
import traceback
import zipfile

from pathlib import Path


WORK_DIR = Path("/tmp/driver_sproc")
TESTS_ZIP = "driver_tests.zip"
# The VARIANT result is capped at 16 MB; keep the tail of the log, where the
# pytest summary is.
MAX_LOG_CHARS = 8_000_000
_DEFAULT_PYTEST_ARGS = ["-p", "no:cacheprovider", "-rfE", "-m", "not flaky and not slow and not requires_no_mfa"]


def run(session, pytest_args: list, env: dict) -> dict:
    """Run pytest inside the stored procedure.

    ``env`` is merged into ``os.environ`` before the tests import anything.
    """
    shutil.rmtree(WORK_DIR, ignore_errors=True)
    WORK_DIR.mkdir(parents=True)
    src_dir = WORK_DIR / "src"
    log_path = WORK_DIR / "pytest.log"
    junit_path = WORK_DIR / "junit.xml"
    result: dict = {"exit_code": -1, "machine": platform.machine(), "python": platform.python_version()}

    with open(log_path, "w") as log, contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
        try:
            import_dir = Path(sys._xoptions["snowflake_import_directory"])
            with zipfile.ZipFile(import_dir / TESTS_ZIP) as tests_zip:
                tests_zip.extractall(src_dir)
            os.environ.update(env)
            sys.path.insert(0, str(src_dir))
            with contextlib.chdir(src_dir):
                import pytest

                import snowflake.connector

                result["connector_version"] = snowflake.connector.__version__
                result["connector_file"] = snowflake.connector.__file__
                result["exit_code"] = int(
                    pytest.main([*_DEFAULT_PYTEST_ARGS, *pytest_args, f"--junitxml={junit_path}"])
                )
        except Exception:
            traceback.print_exc()

    log_text = log_path.read_text(errors="replace")
    result["log"] = log_text[-MAX_LOG_CHARS:]
    result["junit"] = junit_path.read_text(errors="replace") if junit_path.exists() else ""
    return result
