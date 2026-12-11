"""Fork while another thread makes the first core call, and make a core call in the child.

Usage: fork_during_first_core_call.py <seconds to wait before forking>

The child prints ``ok`` when its call succeeds and ``programming_error`` when
the core rejects it.
"""

from __future__ import annotations

import sys
import threading
import time

from fork_helpers import fork_and_run

from snowflake.connector._internal.api_client.client_api import core_driver
from snowflake.connector.errors import ProgrammingError


def child_main() -> None:
    try:
        core_driver.driver_get_fips_status()
        print("ok", flush=True)
    except ProgrammingError:
        print("programming_error", flush=True)


starter = threading.Thread(target=core_driver.driver_get_fips_status)
starter.start()
time.sleep(float(sys.argv[1]))
assert fork_and_run(child_main) == 0
starter.join()
