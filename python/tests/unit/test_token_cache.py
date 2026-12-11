import importlib
import os
import subprocess
import sys
import textwrap
import types

from unittest import mock

import pytest

from snowflake.connector import token_cache
from snowflake.connector.errors import ProgrammingError


class _AlreadyDeleted(Exception):
    pass


@pytest.fixture
def keyring_errors_loaded():
    fake = types.ModuleType("keyring.errors")
    fake.PasswordDeleteError = _AlreadyDeleted
    with mock.patch.dict("sys.modules", {"keyring.errors": fake}):
        yield


class _Backend:
    def __init__(self, delete_error=None, stored="token"):
        self.delete_error = delete_error
        self.stored = stored
        self.calls = []

    def get_password(self, service, username):
        self.calls.append(("get", service, username))
        return self.stored

    def set_password(self, service, username, password):
        self.calls.append(("set", service, username, password))

    def delete_password(self, service, username):
        self.calls.append(("delete", service, username))
        if self.delete_error is not None:
            raise self.delete_error


@pytest.fixture
def native_setter():
    with mock.patch.object(token_cache.sf_core_python, "set_token_cache_backend", return_value=None) as setter:
        yield setter


_NO_KEYRING_SCRIPT = textwrap.dedent(
    """
    import sys

    from snowflake.connector import token_cache

    assert "keyring" not in sys.modules, "imported on connector import"


    class Backend:
        def get_password(self, service, username):
            return None

        def set_password(self, service, username, password):
            pass

        def delete_password(self, service, username):
            pass


    token_cache.set_token_cache_backend(Backend())
    token_cache.set_token_cache_backend(None)
    assert "keyring" not in sys.modules, "imported by set_token_cache_backend"
    print("ok")
    """
)


class TestDefaultBackend:
    def test_should_not_set_a_backend_on_import(self, native_setter):
        # Given the native setter is observed

        # When the token cache module is imported again
        importlib.reload(token_cache)

        # Then no backend is sent to the core, so the core keeps its own cache
        native_setter.assert_not_called()

    def test_should_send_none_to_core_when_backend_is_cleared(self, native_setter):
        # Given the native setter is observed

        # When the backend is cleared
        token_cache.set_token_cache_backend(None)

        # Then the core receives None and restores its own cache
        native_setter.assert_called_once_with(None)

    def test_should_not_import_keyring_when_backend_is_set_and_cleared(self, tmp_path):
        # Given an importable keyring package that is first on the import path
        (tmp_path / "keyring").mkdir()
        (tmp_path / "keyring" / "__init__.py").write_text("")
        python_path = os.pathsep.join(filter(None, [str(tmp_path), os.environ.get("PYTHONPATH")]))

        # When a fresh interpreter imports the connector, sets a backend, and clears it
        result = subprocess.run(
            [sys.executable, "-c", _NO_KEYRING_SCRIPT],
            env={**os.environ, "PYTHONPATH": python_path},
            capture_output=True,
            text=True,
            timeout=120,
        )

        # Then keyring is never imported
        assert result.returncode == 0, result.stderr
        assert result.stdout.strip() == "ok"


class TestSetTokenCacheBackend:
    def test_should_map_core_calls_to_keyring_methods_under_the_connector_service_name(self, native_setter):
        # Given a keyring-style backend is set
        backend = _Backend()
        token_cache.set_token_cache_backend(backend)
        (adapter,) = native_setter.call_args.args

        # When the core reads, writes, and removes a token
        read = adapter.read("key")
        adapter.write("key", "value")
        adapter.remove("key")

        # Then each call reaches the backend with the connector service name and the cache key as username
        assert read == "token"
        assert backend.calls == [
            ("get", "snowflake_credential_cache", "key"),
            ("set", "snowflake_credential_cache", "key", "value"),
            ("delete", "snowflake_credential_cache", "key"),
        ]

    def test_should_ignore_password_delete_error_when_token_is_absent(self, native_setter, keyring_errors_loaded):
        # Given a backend whose delete_password raises keyring's PasswordDeleteError for an absent token
        backend = _Backend(delete_error=_AlreadyDeleted(), stored=None)
        token_cache.set_token_cache_backend(backend)
        (adapter,) = native_setter.call_args.args

        # When the core removes a token
        adapter.remove("key")

        # Then no exception reaches the core, after the backend confirmed the token is absent
        assert backend.calls == [
            ("delete", "snowflake_credential_cache", "key"),
            ("get", "snowflake_credential_cache", "key"),
        ]

    def test_should_propagate_password_delete_error_when_token_is_still_present(
        self, native_setter, keyring_errors_loaded
    ):
        # Given a backend whose delete_password raises keyring's PasswordDeleteError but keeps the token
        token_cache.set_token_cache_backend(_Backend(delete_error=_AlreadyDeleted(), stored="token"))
        (adapter,) = native_setter.call_args.args

        # When the core removes a token
        # Then the error reaches the core
        with pytest.raises(_AlreadyDeleted):
            adapter.remove("key")

    def test_should_propagate_other_errors_on_remove(self, native_setter, keyring_errors_loaded):
        # Given a backend whose delete_password raises an unrelated error
        token_cache.set_token_cache_backend(_Backend(delete_error=RuntimeError("boom")))
        (adapter,) = native_setter.call_args.args

        # When the core removes a token
        # Then the error reaches the core
        with pytest.raises(RuntimeError, match="boom"):
            adapter.remove("key")

    def test_should_propagate_delete_error_when_keyring_is_not_loaded(self, native_setter):
        # Given keyring is not imported and delete_password raises
        token_cache.set_token_cache_backend(_Backend(delete_error=_AlreadyDeleted()))
        (adapter,) = native_setter.call_args.args

        # When the core removes a token
        # Then the error reaches the core
        with mock.patch.dict("sys.modules", {"keyring.errors": None}), pytest.raises(_AlreadyDeleted):
            adapter.remove("key")

    def test_should_reject_backend_missing_methods(self, native_setter):
        # Given an object with only get_password
        class Partial:
            def get_password(self, service, username): ...

        # When it is set as the backend
        # Then ProgrammingError lists both missing methods and the core is not called
        with pytest.raises(ProgrammingError, match="missing set_password, delete_password"):
            token_cache.set_token_cache_backend(Partial())
        native_setter.assert_not_called()


class TestBackendChangeLog:
    def test_should_log_backend_type_at_info_when_backend_is_set(self, native_setter):
        # Given the module logger is observed
        with mock.patch.object(token_cache, "logger") as logger:
            # When a backend is set
            token_cache.set_token_cache_backend(_Backend())

        # Then INFO names the backend type and nothing else
        logger.info.assert_called_once_with(
            "Token cache backend set to %s", f"{_Backend.__module__}.{_Backend.__qualname__}"
        )

    def test_should_log_at_info_when_backend_is_cleared(self, native_setter):
        # Given the module logger is observed
        with mock.patch.object(token_cache, "logger") as logger:
            # When the backend is cleared
            token_cache.set_token_cache_backend(None)

        # Then INFO says the connector's own cache is in use
        logger.info.assert_called_once_with("Token cache backend cleared; the connector's own cache is in use")
