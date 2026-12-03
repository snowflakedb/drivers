import asyncio
import json
import logging
import socket
import threading
import time

from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlparse

import pytest

from tests.compatibility import IS_UNIVERSAL_DRIVER


if not IS_UNIVERSAL_DRIVER:
    pytest.skip("The token cache backend API exists only in the universal driver", allow_module_level=True)

from snowflake.connector.token_cache import (
    TOKEN_CACHE_SERVICE_NAME,
    set_token_cache_backend,
)


CORE_LOGGER = "snowflake.connector._core"
BACKEND_FAILURE = "Token cache backend call failed"


class InMemoryBackend:
    def __init__(self):
        self._lock = threading.Lock()
        self.store: dict[tuple[str, str], str] = {}
        self.calls: list[tuple[str, str, str]] = []

    def get_password(self, service, username):
        with self._lock:
            self.calls.append(("get", service, username))
            return self.store.get((service, username))

    def set_password(self, service, username, password):
        with self._lock:
            self.calls.append(("set", service, username))
            self.store[(service, username)] = password

    def delete_password(self, service, username):
        with self._lock:
            self.calls.append(("delete", service, username))
            self.store.pop((service, username), None)


class FailingBackend(InMemoryBackend):
    def get_password(self, service, username):
        super().get_password(service, username)
        raise RuntimeError("keychain is locked")

    def set_password(self, service, username, password):
        super().set_password(service, username, password)
        raise RuntimeError("keychain is locked")


@pytest.fixture
def backend():
    backend = InMemoryBackend()
    set_token_cache_backend(backend)
    try:
        yield backend
    finally:
        set_token_cache_backend(None)


@pytest.fixture
def failing_backend():
    backend = FailingBackend()
    set_token_cache_backend(backend)
    try:
        yield backend
    finally:
        set_token_cache_backend(None)


def _mfa_params(server_url, user):
    return {
        "server_url": server_url,
        "authenticator": "USERNAME_PASSWORD_MFA",
        "user": user,
        "password": "test_password",  # pragma: allowlist secret
        "private_key_file": None,
        "client_store_temporary_credential": True,
    }


def _mfa_connect(int_test_connection_factory, wiremock, user="token_cache_backend_user"):
    conn = int_test_connection_factory(**_mfa_params(wiremock.http_url(), user))
    conn.close(retry=False)


async def _async_mfa_connect(server_url, user):
    from snowflake.connector import aio

    parsed = urlparse(server_url)
    conn = await aio.connect(
        account="test_account",
        database="test_database",
        schema="test_schema",
        warehouse="test_warehouse",
        role="test_role",
        protocol=parsed.scheme,
        host=parsed.hostname,
        port=parsed.port,
        **_mfa_params(server_url, user),
    )
    await conn.close(retry=False)


def _deliver_browser_token(wiremock, token):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        requests = wiremock.get_requests("/session/authenticator-request.*")
        if requests:
            port = int(json.loads(requests[0]["body"])["data"]["BROWSER_MODE_REDIRECT_PORT"])
            with socket.create_connection(("127.0.0.1", port), timeout=5) as sock:
                sock.sendall(f"GET /?token={token} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode())
                sock.recv(4096)
            return
        time.sleep(0.2)
    raise TimeoutError("authenticator-request never arrived at WireMock")


def _browser_params(wiremock):
    return {
        "server_url": wiremock.http_url(),
        "authenticator": "EXTERNALBROWSER",
        "password": None,
        "private_key_file": None,
        "authentication_timeout": 30,
        "client_store_temporary_credential": True,
    }


def _backend_warnings(caplog):
    return [
        r.getMessage()
        for r in caplog.records
        if r.name == CORE_LOGGER and r.levelno >= logging.WARNING and BACKEND_FAILURE in r.getMessage()
    ]


@pytest.mark.skip_reference(reason="set_token_cache_backend is new in the universal driver")
class TestTokenCacheBackend:
    def test_should_store_mfa_token_in_custom_backend(self, int_test_connection_factory, wiremock, backend):
        # Given a custom token cache backend is set and the server returns an MFA token on login
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")

        # When the client logs in with USERNAME_PASSWORD_MFA and token caching enabled
        _mfa_connect(int_test_connection_factory, wiremock)

        # Then the MFA token is written to the custom backend under the connector service name
        assert list(backend.store.values()) == ["mock_mfa_token_from_server"]
        ((service, username),) = backend.store
        assert service == TOKEN_CACHE_SERVICE_NAME
        assert username.startswith("SnowflakeTokenCache.v2.MfaToken.")

    def test_should_log_in_with_mfa_token_read_from_custom_backend(
        self, int_test_connection_factory, wiremock, backend
    ):
        # Given a first login stored an MFA token in the custom backend
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")
        _mfa_connect(int_test_connection_factory, wiremock)
        # And the server now accepts only a login that sends a cached MFA token
        wiremock.reset()
        wiremock.add_mapping("auth/mfa_login_success_with_cached_token.json")
        backend.calls.clear()

        # When the client logs in again
        _mfa_connect(int_test_connection_factory, wiremock)

        # Then the token is read from the custom backend
        ((service, username),) = backend.store
        assert ("get", service, username) in backend.calls

    def test_should_delete_rejected_mfa_token_from_custom_backend(self, int_test_connection_factory, wiremock, backend):
        # Given a first login stored an MFA token in the custom backend
        user = "wiremock_mfa_cached_token_rejected"
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")
        _mfa_connect(int_test_connection_factory, wiremock, user=user)
        ((service, username),) = backend.store
        # And the server now rejects the cached MFA token but accepts an interactive login
        wiremock.add_mapping("auth/mfa_login_cached_token_rejected.json")
        backend.calls.clear()

        # When the client logs in again
        _mfa_connect(int_test_connection_factory, wiremock, user=user)

        # Then the rejected token is deleted from the backend and replaced by the new one
        assert backend.calls == [
            ("get", service, username),
            ("delete", service, username),
            ("get", service, username),
            ("set", service, username),
        ]
        assert backend.store == {(service, username): "mock_mfa_token_from_server"}

    def test_should_store_id_token_in_custom_backend(self, int_test_connection_factory, wiremock, backend, monkeypatch):
        # Given a custom backend, a no-op browser opener, and a server that returns an ID token after SSO
        monkeypatch.setenv("SF_TEST_BROWSER_OPENER", "noop")
        wiremock.add_mapping("auth/external_browser_authenticator_request.json")
        wiremock.add_mapping("auth/login_success_external_browser_with_id_token.json")
        watcher = threading.Thread(target=_deliver_browser_token, args=(wiremock, "browser_sso_token"), daemon=True)
        watcher.start()

        # When the client logs in with EXTERNALBROWSER and token caching enabled
        int_test_connection_factory(**_browser_params(wiremock)).close(retry=False)
        watcher.join(timeout=20)

        # Then the ID token is written to the custom backend
        assert list(backend.store.values()) == ["mock_id_token_from_server"]
        ((service, username),) = backend.store
        assert service == TOKEN_CACHE_SERVICE_NAME
        assert username.startswith("SnowflakeTokenCache.v2.IdToken.")

    def test_should_log_in_with_id_token_read_from_custom_backend(
        self, int_test_connection_factory, wiremock, backend, monkeypatch
    ):
        # Given a first SSO login stored an ID token in the custom backend
        monkeypatch.setenv("SF_TEST_BROWSER_OPENER", "noop")
        wiremock.add_mapping("auth/external_browser_authenticator_request.json")
        wiremock.add_mapping("auth/login_success_external_browser_with_id_token.json")
        watcher = threading.Thread(target=_deliver_browser_token, args=(wiremock, "browser_sso_token"), daemon=True)
        watcher.start()
        int_test_connection_factory(**_browser_params(wiremock)).close(retry=False)
        watcher.join(timeout=20)
        # And the server now accepts only a login with a cached ID token
        wiremock.reset()
        wiremock.add_mapping("auth/login_success_cached_id_token.json")
        backend.calls.clear()

        # When the client logs in again
        int_test_connection_factory(**_browser_params(wiremock)).close(retry=False)

        # Then the token is read from the custom backend and sent as an ID_TOKEN login
        ((service, username),) = backend.store
        assert ("get", service, username) in backend.calls
        (login,) = wiremock.get_requests("/session/v1/login-request.*")
        assert json.loads(login["body"])["data"]["AUTHENTICATOR"] == "ID_TOKEN"

    def test_should_store_mfa_token_in_custom_backend_from_async_connection(self, wiremock, backend):
        # Given a custom backend and a server that returns an MFA token on login
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")

        # When an aio connection logs in with USERNAME_PASSWORD_MFA and token caching enabled
        asyncio.run(_async_mfa_connect(wiremock.http_url(), "token_cache_backend_async_user"))

        # Then the MFA token is written to the custom backend
        assert list(backend.store.values()) == ["mock_mfa_token_from_server"]

    def test_should_log_in_and_warn_with_exception_type_when_custom_backend_raises(
        self, int_test_connection_factory, wiremock, failing_backend, caplog
    ):
        # Given a custom backend whose get_password and set_password raise RuntimeError("keychain is locked")
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")

        # When the client logs in with token caching enabled
        with caplog.at_level(logging.DEBUG), caplog.at_level(logging.DEBUG, logger=CORE_LOGGER):
            _mfa_connect(int_test_connection_factory, wiremock)

        # Then the login succeeds after the backend was asked to read and to store the token
        assert [call[0] for call in failing_backend.calls] == ["get", "set"]
        # And each failure is a warning that names only the exception type
        warnings = _backend_warnings(caplog)
        assert len(warnings) == 2
        assert all("RuntimeError" in message for message in warnings)
        # And the exception message is never logged
        assert not any("keychain is locked" in r.getMessage() for r in caplog.records)

    def test_should_store_tokens_from_concurrent_logins(self, int_test_connection_factory, wiremock, backend):
        # Given a custom backend and a server that returns an MFA token on login
        wiremock.add_mapping("auth/mfa_login_success_with_mfa_token.json")
        users = [f"token_cache_backend_user_{i}" for i in range(8)]

        # When eight users log in from separate threads at the same time
        with ThreadPoolExecutor(max_workers=len(users)) as pool:
            for future in [pool.submit(_mfa_connect, int_test_connection_factory, wiremock, user) for user in users]:
                future.result(timeout=60)

        # Then each login stored its own token in the backend
        assert len(backend.store) == len(users)
        assert set(backend.store.values()) == {"mock_mfa_token_from_server"}
