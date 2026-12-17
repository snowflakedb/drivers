from __future__ import annotations

import types

import pytest

from snowflake.connector._internal import redirect_input
from snowflake.connector.errors import OperationalError


LOGIN_URL = "https://snowflake.com/oauth/authorize?state=abc"


class TestAskForRedirect:
    @pytest.mark.parametrize(
        ("authenticator", "prompt"),
        [
            ("EXTERNALBROWSER", "Enter the URL the SSO URL redirected you to: "),
            ("OAUTH_AUTHORIZATION_CODE", "Enter the URL the OAuth flow redirected you to: "),
        ],
    )
    def test_prints_login_url_then_returns_pasted_url(self, monkeypatch, capsys, authenticator, prompt):
        pasted = "http://127.0.0.1:8001/?code=xyz&state=abc"
        prompts: list[str] = []

        def answer(text):
            prompts.append(text)
            return pasted

        monkeypatch.setattr("builtins.input", answer)

        assert redirect_input._ask_for_redirect(LOGIN_URL, authenticator) == pasted
        assert capsys.readouterr().out == (
            "We were unable to open a browser window for you, please open the URL manually then paste "
            f"the URL you are redirected to into the terminal:\n{LOGIN_URL}\n"
        )
        assert prompts == [prompt]

    def test_end_of_input_propagates(self, monkeypatch):
        def closed_stdin(prompt):
            raise EOFError

        monkeypatch.setattr("builtins.input", closed_stdin)

        with pytest.raises(EOFError):
            redirect_input._ask_for_redirect(LOGIN_URL, "OAUTH_AUTHORIZATION_CODE")


class TestRegisterRedirectInputProvider:
    @pytest.mark.parametrize("on_calling_thread", [True, False])
    def test_registers_provider_with_connection_handle(self, redirect_input_registrations, on_calling_thread):
        handle = types.SimpleNamespace(id=7, magic=11)

        redirect_input.register_redirect_input_provider(handle, on_calling_thread=on_calling_thread)

        assert redirect_input_registrations == [(7, 11, redirect_input._ask_for_redirect, on_calling_thread)]

    @pytest.mark.parametrize(
        ("status", "reason"),
        [
            (1, "the connection handle is not known to the core"),
            (2, "the native core was not initialized"),
            (3, "the native runtime could not be started"),
            (9, "status 9"),
        ],
    )
    def test_failed_registration_raises_operational_error(self, monkeypatch, status, reason):
        monkeypatch.setattr(
            redirect_input,
            "sf_core_python",
            types.SimpleNamespace(connection_set_redirect_input_provider=lambda *args: status),
        )
        handle = types.SimpleNamespace(id=7, magic=11)

        with pytest.raises(OperationalError, match=f"Could not register the redirect URL prompt: {reason}\\."):
            redirect_input.register_redirect_input_provider(handle, on_calling_thread=True)


class TestConnectionRegistersRedirectInputProvider:
    def test_sync_connection_from_connection_name_registers_on_calling_thread(
        self, mock_db_api, redirect_input_registrations, isolate_application_detection
    ):
        from snowflake.connector.connection import Connection

        conn = Connection(connection_name="headless")
        conn.auto_cleanup = False

        assert conn.config.authenticator is None
        assert redirect_input_registrations == [(42, 0, redirect_input._ask_for_redirect, True)]

    def test_async_connection_registers_on_worker_thread(
        self, mock_async_db_api, redirect_input_registrations, isolate_application_detection
    ):
        import asyncio

        from snowflake.connector.aio.connection._connection import Connection as AsyncConnection

        asyncio.run(AsyncConnection(connection_name="headless").connect())

        assert redirect_input_registrations == [(42, 0, redirect_input._ask_for_redirect, False)]
