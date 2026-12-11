from __future__ import annotations

import errno
import os

from typing import Any

from .. import description


_STAGE_PREFIXES = ("@", "snow://", "/")


def in_stored_procedure() -> bool:
    # XP overrides this attribute in every stored procedure; read it at call time to see that.
    return description.PLATFORM == "XP"


def unquoted_stage_ref(path: str) -> str:
    """Add an ``@`` prefix and strip quoting; the streaming RPC takes the stage name as a field, not SQL."""
    stripped = path.strip()
    if len(stripped) > 1 and stripped.startswith("'") and stripped.endswith("'"):
        stripped = stripped[1:-1]
    return stripped if stripped.startswith(_STAGE_PREFIXES) else f"@{stripped}"


def stage_transfer_options(options: dict[str, Any] | None) -> dict[str, str]:
    """Stringify an options mapping the way the 4.x connector rendered it into PUT/GET SQL."""
    return {str(name): str(value) for name, value in (options or {}).items()}


def _local_directory(target_directory: str) -> str:
    path = target_directory.strip()
    if len(path) > 1 and path.startswith("'") and path.endswith("'"):
        path = path[1:-1].replace("\\'", "'")
    return path[len("file://") :] if path.startswith("file://") else path


def prepare_stored_procedure_download_directory(target_directory: str) -> None:
    """Create a stored-procedure GET destination, raising ``ValueError`` if it is not writable.

    The 4.x connector did this in the stored-procedure file-operation parser, and procedures
    catch the ``ValueError``. The core driver reports an unwritable destination only as an
    ``OperationalError`` carrying the OS error.
    """
    path = _local_directory(target_directory)
    if not path:
        return
    if not os.path.exists(path):
        try:
            os.makedirs(path)
        except OSError as err:
            if err.errno == errno.EROFS:
                raise ValueError(f"Only /tmp is writable, received {path}") from err
            raise
    if not os.access(path, os.W_OK):
        raise ValueError(f"Only /tmp is writable, received {path}")
