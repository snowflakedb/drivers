"""Integration tests for ``connection.rest._renew_session()`` via Wiremock.

snowflake-core sends its own REST requests with ``connection.rest.token``. When
one reports an expired session token, it calls ``_renew_session()`` and reads
``connection.rest.token`` again before retrying.
"""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing

import pytest

from snowflake.connector.network import ReauthenticationRequest


class TestRenewSession:
    def test_should_return_renewed_tokens_after_renew_session(self, int_test_connection_factory, wiremock):
        wiremock.add_mapping("auth/login_success_jwt.json")
        wiremock.add_mapping("session/token_request_renew_success.json")

        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as connection:
            connection.rest._renew_session()

            assert connection.rest.token == "renewed-session-token", "rest.token must return the renewed session token"
            assert connection.rest.master_token == "renewed-master-token", (
                "rest.master_token must return the renewed master token"
            )

    def test_should_send_renewed_token_on_next_request_after_renew_session(self, int_test_connection_factory, wiremock):
        wiremock.add_mapping("auth/login_success_jwt.json")
        wiremock.add_mapping("session/token_request_renew_success.json")
        wiremock.add_mapping("session/query_success_with_renewed_token.json")

        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as connection:
            connection.rest._renew_session()

            with connection.cursor() as cur:
                cur.execute("SELECT 1")
                assert cur.fetchone() == ("authenticated with renewed token",), (
                    "a query after renewal must authenticate with the renewed session token"
                )

    @pytest.mark.skip_reference(reason="the reference driver renews once per call, so the second call fails")
    def test_should_share_one_renewal_between_threads_renewing_at_once(self, int_test_connection_factory, wiremock):
        wiremock.add_mapping("auth/login_success_jwt.json")
        wiremock.add_mapping("session/token_request_renew_success_delayed.json")

        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as connection:
            with ThreadPoolExecutor(max_workers=2) as pool:
                renewals = [pool.submit(connection.rest._renew_session) for _ in range(2)]
                for renewal in renewals:
                    renewal.result()

            assert connection.rest.token == "renewed-session-token", "both threads must leave the renewed token"
            assert len(wiremock.get_requests("/session/token-request.*")) == 1, (
                "a renewal that waited on one in flight must reuse its tokens instead of renewing again"
            )

    @pytest.mark.skip_reference(reason="Connection.expired RPC is universal-driver only")
    def test_should_raise_and_mark_expired_when_renew_session_returns_390114(
        self, int_test_connection_factory, wiremock
    ):
        wiremock.add_mapping("auth/login_success_jwt.json")
        wiremock.add_mapping("session/token_request_gs_390114.json")

        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as connection:
            with pytest.raises(ReauthenticationRequest, match="Master token can never be renewed") as exc_info:
                connection.rest._renew_session()

            assert exc_info.value.errno == 390114, "the error must carry the GS code the server returned"
            assert connection.expired is True, "390114 on RENEW must mark the connection expired"

    @pytest.mark.skip_reference(reason="Connection.expired RPC is universal-driver only")
    def test_should_raise_reauthentication_request_when_automatic_refresh_returns_390114(
        self, int_test_connection_factory, wiremock
    ):
        wiremock.add_mapping("auth/login_success_jwt.json")
        wiremock.add_mapping("session/query_401_always.json")
        wiremock.add_mapping("session/token_request_gs_390114.json")

        with closing(int_test_connection_factory(server_url=wiremock.http_url())) as connection:
            with connection.cursor() as cur:
                with pytest.raises(ReauthenticationRequest, match="Master token can never be renewed") as exc_info:
                    cur.execute("SELECT 1")

            assert exc_info.value.errno == 390114, "the error must carry the GS code the server returned"
            assert connection.expired is True, "390114 on refresh must mark the connection expired"
