"""Choose where the connector caches SSO, MFA, and OAuth tokens."""

from __future__ import annotations

import sys

from typing import Protocol

from ._internal.api_client import sf_core_python
from ._internal.logging import get_logger
from .errors import ProgrammingError


__all__ = ["TOKEN_CACHE_SERVICE_NAME", "TokenCacheBackend", "set_token_cache_backend"]

logger = get_logger(__name__)

TOKEN_CACHE_SERVICE_NAME: str = sf_core_python.token_cache_service_name()
"""Service name the connector passes to every backend call.

A backend that also holds other applications' secrets can use it to find, list, or migrate the
connector's entries.
"""

_BACKEND_METHODS = ("get_password", "set_password", "delete_password")


class TokenCacheBackend(Protocol):
    """The subset of ``keyring.backend.KeyringBackend`` the connector calls."""

    def get_password(self, service: str, username: str) -> str | None: ...

    def set_password(self, service: str, username: str, password: str) -> None: ...

    def delete_password(self, service: str, username: str) -> None: ...


class _KeyringBackendAdapter:
    def __init__(self, backend: TokenCacheBackend) -> None:
        self._backend = backend

    def read(self, key: str) -> str | None:
        return self._backend.get_password(TOKEN_CACHE_SERVICE_NAME, key)

    def write(self, key: str, token: str) -> None:
        self._backend.set_password(TOKEN_CACHE_SERVICE_NAME, key, token)

    def remove(self, key: str) -> None:
        try:
            self._backend.delete_password(TOKEN_CACHE_SERVICE_NAME, key)
        except Exception as exc:
            keyring_errors = sys.modules.get("keyring.errors")
            if keyring_errors is None or not isinstance(exc, keyring_errors.PasswordDeleteError):
                raise
            # keyring's macOS backend raises PasswordDeleteError for any failed delete today, not
            # only for a missing entry, so the token counts as absent only when a read confirms it.
            if self._backend.get_password(TOKEN_CACHE_SERVICE_NAME, key) is not None:
                raise


def set_token_cache_backend(backend: TokenCacheBackend | None) -> None:
    """Store cached tokens through ``backend``, for every connection in this process.

    ``backend`` takes the ``keyring`` backend methods, so a ``keyring.backend.KeyringBackend`` works
    as is. It replaces ``keyring.set_keyring(...)``, which the connector does not consult. Tokens are
    stored under the service name ``TOKEN_CACHE_SERVICE_NAME`` with the cache key as the username.
    Until this function is called, and after it is called with ``None``, the connector uses its own
    cache in the OS credential store, and a failure to open that cache fails the connection.

    Only connections with ``client_store_temporary_credential`` enabled read or write the cache. A
    login uses the backend that was set when it started.

    ``backend`` receives SSO, MFA, and OAuth tokens as plain strings and must not log or expose them.
    Its methods must be ordinary synchronous functions: an ``async def`` method returns a coroutine,
    and the call fails. They run on driver threads, possibly at the same time, so ``backend`` must be
    thread-safe, and they must not call back into the connector.

    A call that does not return within 30 seconds counts as failed, while the method keeps running in
    the background. Until then, other logins for the same user that wait for the same cached token
    wait as well. At most 32 calls can be running at once; further calls fail without reaching
    ``backend`` until one returns.

    A failure, whether an exception, a timeout, or the call limit, is logged as a warning that names
    only its type, the message is never logged, and the login continues without the
    cached token. A ``keyring.errors.PasswordDeleteError`` from ``delete_password`` is not logged when
    ``get_password`` then returns ``None``, because the token is already absent.

    Raises:
        ProgrammingError: ``backend`` is missing ``get_password``, ``set_password``, or ``delete_password``.
    """
    adapter: _KeyringBackendAdapter | None = None
    if backend is not None:
        missing = [name for name in _BACKEND_METHODS if not callable(getattr(backend, name, None))]
        if missing:
            raise ProgrammingError(
                msg=(
                    f"Token cache backend {type(backend).__name__} is missing {', '.join(missing)}. "
                    "Pass an object with get_password, set_password, and delete_password, "
                    "such as a keyring backend."
                )
            )
        adapter = _KeyringBackendAdapter(backend)
    sf_core_python.set_token_cache_backend(adapter)
    if backend is None:
        logger.info("Token cache backend cleared; the connector's own cache is in use")
    else:
        logger.info(
            "Token cache backend set to %s",
            f"{type(backend).__module__}.{type(backend).__qualname__}",
        )
