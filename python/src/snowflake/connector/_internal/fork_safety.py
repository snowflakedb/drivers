"""Fork-safety tracking for connections and cursors.

- :class:`ForkAware` tracks ``_owner_pid`` and compares it with ``os.getpid()``.
  The comparison is too slow to run per row.
- :class:`ForkInvalidatable` extends :class:`ForkAware` for hot-path objects
  (such as cursors). An ``os.register_at_fork(after_in_child=...)`` hook flips
  them to closed once after ``fork()``, so their happy path only checks the
  existing closed flag.

``fork()`` called from C code, as uWSGI does by default, does not run the hook.
The PID comparison still detects the fork there, but a cursor that already
buffered rows keeps serving them in the child.
"""

from __future__ import annotations

import abc
import logging
import os
import weakref

from ..errors import ProgrammingError


logger = logging.getLogger(__name__)

_HAS_AT_FORK: bool = hasattr(os, "register_at_fork")
_LIVE_OBJECTS: dict[int, weakref.ref[ForkInvalidatable]] = {}


def _remove_live_object(ref: weakref.ref[ForkInvalidatable]) -> None:
    _LIVE_OBJECTS.pop(id(ref), None)


def _on_fork_child() -> None:
    refs = list(_LIVE_OBJECTS.values())
    _LIVE_OBJECTS.clear()
    for ref in refs:
        obj = ref()
        if obj is not None:
            try:
                obj._invalidate_after_fork()
            except Exception:
                logger.debug("Failed to invalidate %s after fork", type(obj).__name__, exc_info=True)


if _HAS_AT_FORK:
    os.register_at_fork(after_in_child=_on_fork_child)


class ForkAware:
    """Mixin for objects tied to the process that opened them."""

    _owner_pid: int | None = None

    def _record_owner_pid(self) -> None:
        self._owner_pid = os.getpid()

    def _is_inherited_through_fork(self) -> bool:
        return self._owner_pid is not None and self._owner_pid != os.getpid()

    def _raise_if_inherited_through_fork(self) -> None:
        if self._is_inherited_through_fork():
            raise ProgrammingError(
                msg=(
                    f"This connection or cursor was opened in process {self._owner_pid}, and this process "
                    f"({os.getpid()}) was created from it by fork(). The connector cannot be used in a forked "
                    "process: fork() has to happen before the connector is used for the first time, that is "
                    "before any connect() or other connector call. Open connections after the fork instead, "
                    'for example in a gunicorn post_fork hook, or start the child process with the "spawn" method.'
                )
            )


class ForkInvalidatable(ForkAware, abc.ABC):
    """Mixin for fork-aware objects invalidated once in the child after ``fork()``."""

    def _register_for_fork(self) -> None:
        self._record_owner_pid()
        if not _HAS_AT_FORK:
            return
        ref = weakref.ref(self, _remove_live_object)
        _LIVE_OBJECTS[id(ref)] = ref

    @abc.abstractmethod
    def _invalidate_after_fork(self) -> None: ...
