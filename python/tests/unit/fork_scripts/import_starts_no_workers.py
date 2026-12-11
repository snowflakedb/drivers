"""Print the number of tokio workers after importing the connector."""

from __future__ import annotations

from fork_helpers import tokio_workers

import snowflake.connector  # noqa: F401


print(tokio_workers())
