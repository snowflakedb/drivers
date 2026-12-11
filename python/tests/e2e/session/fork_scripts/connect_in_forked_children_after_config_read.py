"""Read the connector configuration, fork twice, and run a query on a new connection in each child.

Usage: connect_in_forked_children_after_config_read.py <connection parameters JSON file>

The parent reads a ``config.toml`` through the connector's config manager but
never connects. Output has the same shape as ``connect_in_forked_children.py``.
"""

from __future__ import annotations

import os
import sys
import tempfile

from pathlib import Path


CONNECTION_NAME = "from_config_toml"

home = Path(tempfile.mkdtemp(prefix="snowflake_home_"))
config_file = home / "config.toml"
config_file.write_text(f'default_connection_name = "{CONNECTION_NAME}"\n')
config_file.chmod(0o600)
os.environ["SNOWFLAKE_HOME"] = str(home)

import connect_in_forked_children as forked_children  # noqa: E402

from snowflake.connector.config_manager import CONFIG_MANAGER  # noqa: E402


if __name__ == "__main__":
    assert CONFIG_MANAGER["default_connection_name"] == CONNECTION_NAME
    sys.exit(forked_children.main())
