"""Connection precondition decorators shared by sync and async connection implementations."""

from __future__ import annotations

import os

from typing import TYPE_CHECKING

from ...errors import DatabaseError, ProgrammingError
from ..decorators import wrap_method_with_sync_pre
from ..errorcode import ER_CONNECTION_IS_CLOSED
from ..sqlstate import SQLSTATE_CONNECTION_NOT_EXISTS
from .connection_types import F


if TYPE_CHECKING:
    from ...aio.connection import Connection as AsyncConnection
    from ...connection import Connection


def is_inherited_through_fork(owner_pid: int | None) -> bool:
    """Whether an object owned by ``owner_pid`` was copied into this process by ``fork()``."""
    return owner_pid is not None and owner_pid != os.getpid()


def raise_if_inherited_through_fork(owner_pid: int | None) -> None:
    if is_inherited_through_fork(owner_pid):
        raise ProgrammingError(
            msg=(
                f"This connection or cursor was opened in process {owner_pid}, and this process "
                f"({os.getpid()}) was created from it by fork(). The connector cannot be used in a forked "
                "process: fork() has to happen before the connector is used for the first time, that is "
                "before any connect() or other connector call. Open connections after the fork instead, "
                'for example in a gunicorn post_fork hook, or start the child process with the "spawn" method.'
            )
        )


def _raise_if_connection_closed(self: Connection | AsyncConnection) -> None:
    raise_if_inherited_through_fork(self._owner_pid)
    # TODO: it should rather raise InterfaceError, consider to align with the cursor
    if self.conn_handle is None or self.is_closed():
        raise DatabaseError(
            msg="Connection is closed.",
            errno=ER_CONNECTION_IS_CLOSED,
            sqlstate=SQLSTATE_CONNECTION_NOT_EXISTS,
        )


def requires_open(func: F) -> F:
    """Raise ``DatabaseError`` if the connection is closed, ``ProgrammingError`` if it was opened before fork()."""
    return wrap_method_with_sync_pre(func, pre=_raise_if_connection_closed)
