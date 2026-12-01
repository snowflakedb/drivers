"""Print the tokio worker count and the config file names available right after import."""

from __future__ import annotations

from fork_helpers import tokio_workers

import snowflake.connector  # noqa: F401

from snowflake.connector import config_manager, constants


print(
    tokio_workers(),
    constants.CONFIG_FILE.name,
    constants.CONNECTIONS_FILE.name,
    config_manager.CONFIG_FILE == constants.CONFIG_FILE,
)
