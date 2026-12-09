"""
Unit tests for SnowflakeRestful's raw HTTP failure handling.

When ``fetch(..., raise_raw_http_failure=True)`` (or ``request()``) hits a
>= 400 response, the universal driver raises ``OperationalError`` carrying the
HTTP status on a dedicated ``http_status`` attribute. Snowflake CLI depends on
this attribute to branch on status codes (e.g. treat 404 as "does not exist")
without parsing the message string.

``request()`` accepts ``get`` and ``post`` for both clients, sends every
request through the core's ``connection_send_http`` and returns the server JSON
unchanged.
"""

import json

from types import SimpleNamespace

import pytest

from snowflake.connector._internal import snowflake_restful
from snowflake.connector._internal.snowflake_restful import SnowflakeRestful
from snowflake.connector.errors import OperationalError


@pytest.mark.parametrize("status_code", [400, 401, 404, 409, 500, 503])
def test_from_http_response_sets_http_status(status_code):
    err = OperationalError.from_http_response(status_code, response_body=b"boom")

    assert isinstance(err, OperationalError)
    assert err.http_status == status_code


def test_from_http_response_includes_status_in_message():
    err = OperationalError.from_http_response(404, response_body=b"not found")

    assert "HTTP 404" in str(err)


def test_from_http_response_truncates_large_body():
    err = OperationalError.from_http_response(500, response_body=b"x" * 1000)

    # Body is truncated to 200 chars to avoid flooding the message.
    assert len(str(err)) < 400
    assert err.http_status == 500


class _FakeInfo:
    def __init__(self, user_agent):
        self.user_agent = user_agent


class _FakeConnection:
    def __init__(self, user_agent):
        self._info = _FakeInfo(user_agent)

    def _get_connection_info(self):
        return self._info


def test_get_user_agent_returns_core_value():
    rest = SnowflakeRestful(_FakeConnection("PythonConnector/5.0.0 (Linux-x86_64)"))
    assert rest.get_user_agent() == "PythonConnector/5.0.0 (Linux-x86_64)"


@pytest.mark.parametrize("empty", ["", None])
def test_get_user_agent_returns_none_when_unset(empty):
    rest = SnowflakeRestful(_FakeConnection(empty))
    assert rest.get_user_agent() is None


QUERY_REQUEST_URL = "/queries/v1/query-request"
QUERY_ID = "01b2c3d4-0000-1111-0000-000000000001"
SFSQL_HEADERS = {"Content-Type": "application/json", "Accept": "application/snowflake"}


class _FakeHttpConnection:
    def __init__(self, server_url="https://snowflake.com:443"):
        self.conn_handle = object()
        self._info = SimpleNamespace(server_url=server_url, port=443, host="snowflake.com")

    def _get_connection_info(self):
        return self._info


def _capture_send_http(monkeypatch, status_code, response_body):
    sent = []

    def fake_send_http(**kwargs):
        sent.append(kwargs)
        return SimpleNamespace(status_code=status_code, headers={}, body=response_body)

    monkeypatch.setattr(snowflake_restful.core_driver, "connection_send_http", fake_send_http)
    return sent


@pytest.mark.parametrize(
    "url, client",
    [
        (f"/queries/{QUERY_ID}/result", "sfsql"),
        (QUERY_REQUEST_URL, "sfsql"),
        (f"/monitoring/queries/{QUERY_ID}", "rest"),
    ],
)
def test_get_requests_send_raw_http_for_both_clients(monkeypatch, url, client):
    sent = _capture_send_http(monkeypatch, 200, b'{"success": true, "data": {"queries": []}}')
    connection = _FakeHttpConnection()

    ret = SnowflakeRestful(connection).request(url, method="get", client=client)

    assert ret == {"success": True, "data": {"queries": []}}
    accept = "application/snowflake" if client == "sfsql" else "application/json"
    assert [(s["method"], s["url"], s["headers"], s["body"]) for s in sent] == [
        ("get", url, {"Content-Type": "application/json", "Accept": accept}, None)
    ]


@pytest.mark.parametrize("client", ["sfsql", "rest"])
@pytest.mark.parametrize("method", ["put", "delete", "patch"])
def test_methods_other_than_get_and_post_raise(monkeypatch, client, method):
    sent = _capture_send_http(monkeypatch, 200, b"{}")
    connection = _FakeHttpConnection()

    with pytest.raises(ValueError, match=f"Unsupported HTTP method '{method}'"):
        SnowflakeRestful(connection).request(QUERY_REQUEST_URL, {"sqlText": "select 1"}, method=method, client=client)

    assert sent == []


@pytest.mark.parametrize(
    "url, sent_url",
    [
        ("/queries/v1/abort-request", "/queries/v1/abort-request"),
        ("/session/heartbeat", "/session/heartbeat"),
        (f"{QUERY_REQUEST_URL}?requestId={QUERY_ID}", f"{QUERY_REQUEST_URL}?requestId={QUERY_ID}"),
        (
            f"https://snowflake.com:443/queries/v1/abort-request?requestId={QUERY_ID}",
            f"/queries/v1/abort-request?requestId={QUERY_ID}",
        ),
    ],
)
def test_sfsql_post_requests_send_raw_http(monkeypatch, url, sent_url):
    sent = _capture_send_http(monkeypatch, 200, b'{"success": true, "data": null}')
    connection = _FakeHttpConnection()

    ret = SnowflakeRestful(connection).request(url, {"sqlText": "select 1", "requestId": QUERY_ID})

    assert ret == {"success": True, "data": None}
    assert [(s["method"], s["url"], s["headers"], s["body"]) for s in sent] == [
        (
            "post",
            sent_url,
            SFSQL_HEADERS,
            f'{{"sqlText": "select 1", "requestId": "{QUERY_ID}"}}'.encode(),
        )
    ]


def test_sfsql_raw_post_raises_on_http_error_status(monkeypatch):
    _capture_send_http(monkeypatch, 404, b"not found")

    with pytest.raises(OperationalError) as exc_info:
        SnowflakeRestful(_FakeHttpConnection()).request("/queries/v1/abort-request", {})

    assert exc_info.value.http_status == 404


def test_rest_client_request_still_sends_raw_http(monkeypatch):
    sent = _capture_send_http(monkeypatch, 200, b'{"success": true, "data": {"queries": []}}')
    connection = _FakeHttpConnection()

    ret = SnowflakeRestful(connection).request(QUERY_REQUEST_URL, {"sqlText": "select 1"}, client="rest")

    assert ret == {"success": True, "data": {"queries": []}}
    assert [(s["method"], s["url"], s["body"]) for s in sent] == [
        ("post", QUERY_REQUEST_URL, b'{"sqlText": "select 1"}')
    ]


def test_sfsql_query_request_sends_the_body_unchanged_and_returns_the_server_json(monkeypatch):
    server_json = (
        b'{"success": false, "code": "002003", "message": "does not exist",'
        b' "data": {"errorCode": "002003", "sqlState": "42S02", "queryId": "q1"}}'
    )
    sent = _capture_send_http(monkeypatch, 200, server_json)
    body = {
        "sqlText": "select ?",
        "bindings": {"1": {"type": "FIXED", "value": "1"}},
        "asyncExec": True,
        "describeOnly": False,
        "parameters": {"QUERY_TAG": "t"},
    }

    ret = SnowflakeRestful(_FakeHttpConnection()).request(QUERY_REQUEST_URL, body)

    assert ret == {
        "success": False,
        "code": "002003",
        "message": "does not exist",
        "data": {"errorCode": "002003", "sqlState": "42S02", "queryId": "q1"},
    }
    assert [(s["method"], s["url"], s["headers"], json.loads(s["body"])) for s in sent] == [
        ("post", QUERY_REQUEST_URL, SFSQL_HEADERS, body)
    ]


def test_request_rejects_absolute_url_for_another_host(monkeypatch):
    sent = _capture_send_http(monkeypatch, 200, b"{}")

    with pytest.raises(ValueError, match="does not match connection server host"):
        SnowflakeRestful(_FakeHttpConnection()).request(f"https://other.snowflake.com{QUERY_REQUEST_URL}", {})

    assert sent == []
