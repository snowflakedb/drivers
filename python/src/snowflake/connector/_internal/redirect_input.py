"""Asks for the redirect URL when the core cannot open a browser for a browser login.

Once the system browser fails to launch for an EXTERNALBROWSER or
OAUTH_AUTHORIZATION_CODE login, the core calls the provider and waits for it
with no time limit. The provider prints the login URL, then reads the URL the
browser was redirected to from stdin. The core extracts the token or
authorization code from it and completes the login.

The sync connector runs the prompt on the thread that called ``connect()``, so
Ctrl+C interrupts it and Jupyter can serve it. When gevent offloads native
calls, and on the async connector, the prompt runs on a worker thread instead.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from ..errors import OperationalError
from .api_client.bridge import sf_core_python


if TYPE_CHECKING:
    from .protobuf_gen.database_driver_v1_pb2 import ConnectionHandle

_REDIRECT_PROMPTS = {
    "EXTERNALBROWSER": "Enter the URL the SSO URL redirected you to: ",
    "OAUTH_AUTHORIZATION_CODE": "Enter the URL the OAuth flow redirected you to: ",
}


def _ask_for_redirect(login_url: str, authenticator: str) -> str:
    # The pasted URL carries the token or authorization code, so it is returned
    # to core unlogged. EOFError from closed stdin propagates and fails the login.
    print(
        "We were unable to open a browser window for you, please open the URL manually then paste "
        f"the URL you are redirected to into the terminal:\n{login_url}"
    )
    return input(_REDIRECT_PROMPTS[authenticator])


def register_redirect_input_provider(conn_handle: ConnectionHandle, *, on_calling_thread: bool) -> None:
    """Register the prompt for every connection; core calls it only for a browser login.

    With ``on_calling_thread``, ``connection_init`` must be called next from
    this thread through the blocking ``call_proto``.
    """
    try:
        sf_core_python.connection_set_redirect_input_provider(
            conn_handle.id, conn_handle.magic, _ask_for_redirect, on_calling_thread
        )
    except RuntimeError as err:
        raise OperationalError(
            msg=f"Could not register the redirect URL prompt: {err}. Create a new connection and retry."
        ) from err
