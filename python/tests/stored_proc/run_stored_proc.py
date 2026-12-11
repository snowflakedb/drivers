"""Run a pytest selection inside a Snowflake stored procedure.

The procedure installs the connector under test from its packages, out of a conda
channel staged next to it, so the driver's query backend registers on that
connector when the procedure loads. ``SPROC_CONDA_CHANNEL`` names the channel
directory: indexed ``linux-64``, ``linux-aarch64`` and ``noarch`` subdirectories
holding the connector and a snowpark build whose connector bound admits it, in
both package formats. The released connector builds are hidden from the solver,
so it has to pick the staged one. A zip of ``tests/`` and ``sproc_handler.py``
are imported into the procedure, which runs pytest and returns its log and JUnit
report. The log is printed here and the report is written to
``reports/stored_proc.xml``.

Staging a channel and hiding released packages use session parameters that only
test deployments accept, so the target is a test deployment, not a production
account.

Usage, from ``python/`` with the connector installed and ``parameters.json``
pointing at the test deployment::

    SPROC_CONDA_CHANNEL=/path/to/channel python -m tests.stored_proc.run_stored_proc [pytest args...]

Pytest args are paths relative to ``python/``, taken from the command line or,
when there are none, from ``SPROC_PYTEST_ARGS``; with neither,
``DEFAULT_PYTEST_ARGS`` runs.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import sys
import tempfile
import time
import uuid
import zipfile

from pathlib import Path

from snowflake.connector.errors import Error
from tests.config import IN_STORED_PROC_ENV_VAR, get_test_parameters
from tests.connector_factory import ConnectorFactory, create_connection_with_adapter

from . import sproc_handler


PYTHON_DIR = Path(__file__).resolve().parents[2]
REPORT_PATH = PYTHON_DIR / "reports" / "stored_proc.xml"
CHANNEL_STAGE = "DRIVER_SPROC_CHANNEL"
PAYLOAD_STAGE = "DRIVER_SPROC_PAYLOAD"
PROCEDURE = "RUN_DRIVER_TESTS"
UNIVERSAL_DRIVER_BACKEND_PARAMETER = "ENABLE_UNIVERSAL_DRIVER_BACKEND"
DEFAULT_PYTEST_ARGS = ["tests/e2e/stored_proc"]
CONNECTOR_PACKAGE = "snowflake-connector-python"
# Added to stored procedures by name, so its released builds are hidden by name too.
STORED_PROC_CONNECTOR_PACKAGE = "stored-proc-python-connector"
# The staged channel applies only to Anaconda solves.
ARTIFACT_REPOSITORY = "snowflake.snowpark.anaconda_shared_repository"
PACKAGES = (
    "snowflake-snowpark-python",
    CONNECTOR_PACKAGE,
    "pytest",
    "pytest-xdist",
    "cryptography",
    "protobuf",
    "pytz",
    "tomlkit",
    "requests",
)
# Forwarded into the procedure so the tests pick the same database objects and
# result format as the job that launched them.
FORWARDED_TEST_PARAMETERS = (
    "SNOWFLAKE_TEST_DATABASE",
    "SNOWFLAKE_TEST_SCHEMA",
    "SNOWFLAKE_TEST_WAREHOUSE",
    "SNOWFLAKE_TEST_WAREHOUSE_PYTHON",
    "SNOWFLAKE_TEST_ROLE",
)
FORWARDED_ENV_VARS = ("QUERY_RESULT_FORMAT", "SNOWFLAKE_TEST_USE_CORE_ARROW")
CONDA_SUBDIRS = ("linux-64", "linux-aarch64", "noarch")
# snowflake-connector-python-<version>-py<major><minor>_<build number>.conda
_CHANNEL_CONNECTOR = re.compile(r"^snowflake-connector-python-([^-]+)-py(\d)(\d+)_\d+\.(?:conda|tar\.bz2)$")
_CONDA_DIST = re.compile(r"^[A-Za-z0-9._-]+\.tar\.bz2$")
# The repodata call fails intermittently for the larger subdirs; a retry with the
# same arguments succeeds.
REPODATA_ATTEMPTS = 20
REPODATA_RETRY_SECONDS = 5


def main(pytest_args: list[str]) -> int:
    channel = Path(_required_env("SPROC_CONDA_CHANNEL"))
    connector_version, runtime_version = _channel_connector(channel)
    pytest_args = pytest_args or shlex.split(os.environ.get("SPROC_PYTEST_ARGS", "")) or DEFAULT_PYTEST_ARGS
    # tests/e2e/stored_proc/conftest.py fails every test unless the procedure
    # imported this version, i.e. the staged build and not a released one.
    pytest_args = [*pytest_args, f"--expected-connector-version={connector_version}"]

    adapter = ConnectorFactory.create_adapter()
    with tempfile.TemporaryDirectory() as tmp, create_connection_with_adapter(adapter) as conn:
        tests_zip = _zip_tests(Path(tmp) / sproc_handler.TESTS_ZIP)
        cur = conn.cursor()
        # The procedure runs in this session (EXECUTE AS CALLER), so it inherits the setting.
        cur.execute(f"ALTER SESSION SET {UNIVERSAL_DRIVER_BACKEND_PARAMETER} = True")
        database = cur.execute("SELECT CURRENT_DATABASE()").fetchone()[0]
        schema = f"{database}.DRIVER_SPROC_{uuid.uuid4().hex.upper()}"
        channel_stage = f"{schema}.{CHANNEL_STAGE}"
        payload_stage = f"{schema}.{PAYLOAD_STAGE}"
        procedure = f"{schema}.{PROCEDURE}"
        cur.execute("CREATE SCHEMA IDENTIFIER(?)", (schema,), _force_qmark_paramstyle=True)
        try:
            for stage in (channel_stage, payload_stage):
                cur.execute("CREATE STAGE IDENTIFIER(?)", (stage,), _force_qmark_paramstyle=True)
            _stage_channel(cur, channel, channel_stage)
            for path in (tests_zip, Path(sproc_handler.__file__)):
                print(f"Uploading {path.name}")
                _put(cur, path, payload_stage)
            _use_staged_connector(cur, channel_stage)
            cur.execute(_create_procedure_sql(procedure, payload_stage, runtime_version))
            print(f"Running {pytest_args} in {procedure} (Python {runtime_version})")
            cur.execute(
                f"CALL {procedure}(PARSE_JSON(%s)::ARRAY, PARSE_JSON(%s)::OBJECT)",
                (json.dumps(pytest_args), json.dumps(_sproc_env())),
            )
            result = json.loads(cur.fetchone()[0])
        finally:
            cur.execute("DROP SCHEMA IF EXISTS IDENTIFIER(?) CASCADE", (schema,), _force_qmark_paramstyle=True)

    print(result.pop("log"))
    junit = result.pop("junit")
    if junit:
        REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
        REPORT_PATH.write_text(junit)
    print(json.dumps(result, indent=2))
    return result["exit_code"]


def _required_env(name: str) -> str:
    value = os.environ.get(name)
    if not value:
        raise SystemExit(f"{name} must be set")
    return value


def _channel_connector(channel: Path) -> tuple[str, str]:
    """Return the connector version and the CPython version of the channel's builds."""
    found = set()
    for subdir in ("linux-64", "linux-aarch64"):
        for path in (channel / subdir).glob(f"{CONNECTOR_PACKAGE}-*"):
            match = _CHANNEL_CONNECTOR.match(path.name)
            if not match:
                raise SystemExit(f"{path} is not a connector conda package")
            found.add((match[1], f"{match[2]}.{match[3]}"))
    if len(found) != 1:
        raise SystemExit(f"{channel} must hold one connector version for one Python version, got {sorted(found)}")
    return found.pop()


def _stage_channel(cur, channel: Path, stage: str) -> None:
    for subdir in CONDA_SUBDIRS:
        files = sorted(p for p in (channel / subdir).iterdir() if p.is_file())
        if not files:
            raise SystemExit(f"{channel / subdir} is empty")
        for path in files:
            print(f"Uploading {subdir}/{path.name}")
            _put(cur, path, f"{stage}/{subdir}")


def _put(cur, path: Path, location: str) -> None:
    # PUT cannot bind its stage or file path. Both are interpolated on purpose: the stage
    # name is CURRENT_DATABASE() plus a uuid hex, and the path is a local file this script
    # created or a channel file it listed.
    cur.execute(f"PUT 'file://{path.resolve().as_posix()}' @{location} AUTO_COMPRESS=FALSE OVERWRITE=TRUE")


def _use_staged_connector(cur, channel_stage: str) -> None:
    """Point this session's Anaconda solves at the staged channel, without released connectors."""
    hidden = _released_connector_dists(cur)
    # ALTER SESSION cannot bind its value. The stage name is CURRENT_DATABASE() plus a
    # uuid hex, and every dist name matched _CONDA_DIST.
    cur.execute(f"ALTER SESSION SET CONDA_STAGE_CHANNEL_FOR_TESTING = '{channel_stage}'")
    cur.execute(f"ALTER SESSION SET PYTHON_UDF_SOLVER_PACKAGES_TO_REMOVE = '{','.join(hidden)}'")
    cur.execute("ALTER SESSION SET PYTHON_UDF_REMAP_PACKAGE_MAP = '{}'")
    print(f"Hid {len(hidden)} released connector builds")


def _released_connector_dists(cur) -> list[str]:
    timestamp = cur.execute("SELECT SYSTEM$GET_CURRENT_ANACONDA_BUILD_TIMESTAMP()::INTEGER").fetchone()[0]
    dists = []
    for subdir in CONDA_SUBDIRS:
        packages = json.loads(_anaconda_repodata(cur, subdir, timestamp))["packages"]
        for dist, metadata in packages.items():
            if metadata["name"] in (CONNECTOR_PACKAGE, STORED_PROC_CONNECTOR_PACKAGE):
                if not _CONDA_DIST.match(dist):
                    raise SystemExit(f"Unexpected conda dist name {dist!r} in the {subdir} repodata")
                dists.append(dist)
    if not dists:
        raise SystemExit("The deployment reports no released connector builds; the hide list would be empty")
    return dists


def _anaconda_repodata(cur, subdir: str, timestamp: int) -> str:
    for attempt in range(1, REPODATA_ATTEMPTS + 1):
        try:
            return cur.execute(
                "SELECT SYSTEM$ANACONDA_PACKAGES_GET_REPODATA(?, ?, TRUE)",
                (subdir, timestamp),
                _force_qmark_paramstyle=True,
            ).fetchone()[0]
        except (Error, KeyError) as err:
            if attempt == REPODATA_ATTEMPTS:
                raise
            print(f"Reading the {subdir} repodata failed (attempt {attempt}/{REPODATA_ATTEMPTS}): {err}")
            time.sleep(REPODATA_RETRY_SECONDS)
    raise AssertionError("unreachable")


def _zip_tests(target: Path) -> Path:
    tests_dir = PYTHON_DIR / "tests"
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as zf:
        for path in sorted(tests_dir.rglob("*")):
            if path.is_file() and "__pycache__" not in path.parts:
                zf.write(path, path.relative_to(PYTHON_DIR).as_posix())
    return target


def _sproc_env() -> dict[str, str]:
    params = get_test_parameters()
    env = {key: str(params[key]) for key in FORWARDED_TEST_PARAMETERS if params.get(key)}
    env.update({key: os.environ[key] for key in FORWARDED_ENV_VARS if key in os.environ})
    env[IN_STORED_PROC_ENV_VAR] = "1"
    return env


def _create_procedure_sql(procedure: str, payload_stage: str, runtime_version: str) -> str:
    packages = ", ".join(f"'{p}'" for p in PACKAGES)
    handler_module = Path(sproc_handler.__file__).stem
    return f"""
        CREATE OR REPLACE PROCEDURE {procedure}(PYTEST_ARGS ARRAY, ENV OBJECT)
        RETURNS VARIANT
        LANGUAGE PYTHON
        RUNTIME_VERSION = '{runtime_version}'
        ARTIFACT_REPOSITORY = {ARTIFACT_REPOSITORY}
        PACKAGES = ({packages})
        IMPORTS = ('@{payload_stage}/{handler_module}.py', '@{payload_stage}/{sproc_handler.TESTS_ZIP}')
        HANDLER = '{handler_module}.run'
        EXECUTE AS CALLER
    """


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
