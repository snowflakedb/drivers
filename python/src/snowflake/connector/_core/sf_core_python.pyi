"""Type stubs for the sf_core_python native extension (auto-generated)."""

def init(logger_callback: object) -> bool:
    """Initialize the core state: logging and transport.

    Called by the Python connector at import time, before any proto call. Starts
    no threads: the tokio runtime is built by the first call that needs it.

    Returns `troubleshooting_enabled` (whether troubleshooting mode is active at
    init time). Raises `RuntimeError` if core initialization fails.

    If already initialised, returns the current troubleshooting flag without
    creating another [`Bridge`].
    """
    ...

def perf_enabled() -> bool:
    """Returns True if perf_timing feature is compiled in.
    """
    ...

def get_perf_data() -> tuple[int, int, int]:
    """Read-and-reset perf counters. Returns (batch_wait_ns, chunk_download_ns, arrow_decode_ns).
    """
    ...

def reset_perf_metrics() -> None:
    """Reset perf counters without reading.
    """
    ...

def native_arrow_enabled() -> bool:
    """Returns True if the ``native-arrow`` Cargo feature is compiled in.
    """
    ...

def split_sql_script(sql: str, delimiter: str, remove_comments: bool) -> list[tuple[str, bool | None]]:
    """Split a SQL script into statements.

    Each item is the statement text and a PUT/GET flag: `True` for `PUT` and
    `GET`, `False` for other statements and `!` commands, and `None` when the
    text is empty or comment-only. The delimiter is rewritten as `;`.

    An unterminated quote, block comment, or dollar quote keeps the rest of
    the script in that statement. An empty delimiter raises `ValueError`.
    """
    ...

def log_event(level: int, message: str, file: str, line: int, function: str, logger_name: str) -> int:
    """Emit a wrapper-originated log event through the tracing pipeline.

    Uses the same level encoding as the inbound wrapper log callback:
    0=ERROR, 1=WARN, 2=INFO, 3 or higher=DEBUG.

    Returns `0` on success, `1` when the pipeline is uninitialised or the process was forked after
    the native runtime started, and `2` if the body panics.
    """
    ...

def flush_logs(timeout_ms: int | None = None) -> bool:
    """Block until all previously enqueued core and wrapper logs have been delivered
    to the Python logger callback, or `timeout_ms` elapses.

    Releases the GIL while waiting so the background drain thread can acquire it
    to invoke Python logging handlers. Returns `True` when drained within the
    timeout (or when core logging is not yet initialized), and `False`
    immediately when called from a process forked after the native runtime started.
    """
    ...

def call_proto(api: str, method: str, request: bytes) -> tuple[int, bytes]:
    """Synchronous proto API call. Releases the GIL and blocks until complete.

    Returns `(status_code, response_bytes)` where status is:
    - `0` — success
    - `1` — application error (response holds the error payload)
    - `2` — transport error (including panics caught at this boundary)

    Raises `RuntimeError` when `init` has not been called or the tokio runtime
    could not be built, and `ProgrammingError` in a process forked after the
    core was first used.

    Raises the exception of a Python signal handler that runs during the call
    (`KeyboardInterrupt`, or whatever a `SIGALRM` handler raises). The operation
    is cancelled first, which aborts a submitted query server-side, and the call
    waits up to 10 seconds for that cleanup. A second exception or the end of
    that wait abandons the call, which keeps running detached; operations that
    do not observe cancellation are abandoned this way. The exception is raised
    even when the operation completed during the wait, so the caller cannot tell
    whether a state-changing call took effect.
    """
    ...

async def call_proto_async(api: str, method: str, request: bytes) -> object:
    """Async proto API call. Returns a Python awaitable → `(status_code, response)`.

    Same status-code contract as [`call_proto`]: protocol-level failures return
    `(u32, bytes)`. Raises `RuntimeError` when `init` has not been called or the
    tokio runtime could not be built, and `ProgrammingError` in a process forked
    after the core was first used. Signal handlers are Python's event loop's
    concern, so no signal exception is raised from here.

    Python cancel drops the awaitable which fires the CancellationToken.
    """
    ...

def connection_set_browser_opener(conn_id: int, conn_magic: int, opener: object) -> None:
    """Register `opener` as the connection's browser opener for EXTERNALBROWSER and
    OAUTH_AUTHORIZATION_CODE logins, replacing the system browser launch.

    Core calls `opener(url)` from a worker thread, never the thread that called
    `connection_init`. The return value is ignored; a raised exception fails the
    login with the exception text.

    Raises `RuntimeError` if `init` was not called, the connection handle is
    unknown, or the tokio runtime could not be built, and `ProgrammingError` in
    a process forked after the core was first used.
    """
    ...

def connection_set_redirect_input_provider(conn_id: int, conn_magic: int, provider: object, on_calling_thread: bool) -> None:
    """Register `provider` as the connection's redirect-input provider for
    EXTERNALBROWSER and OAUTH_AUTHORIZATION_CODE logins whose system browser
    cannot be opened.

    Core calls `provider(authorize_url, authenticator)`, where `authenticator`
    is `"EXTERNALBROWSER"` or `"OAUTH_AUTHORIZATION_CODE"`, and waits for the
    URL it returns with no time limit. With `on_calling_thread`, the call runs
    on the thread that registered the provider while that thread is blocked in
    `call_proto`, so `connection_init` must be called from it with
    `call_proto`. Without it, the call runs on a blocking worker thread.
    Returning `None` leaves the login waiting on the loopback listener; a raised
    exception fails the login with the exception text. On the calling thread, an
    exception that is not an `Exception` subclass, such as `KeyboardInterrupt`,
    is also raised from `call_proto`.

    Raises `RuntimeError` if `init` was not called, the connection handle is
    unknown, or the tokio runtime could not be built, and `ProgrammingError` in
    a process forked after the core was first used.
    """
    ...

def config_get_paths() -> tuple[str, str]:
    ...

def config_load_all_sections(config_file: str | None, connections_file: str | None, skip_permissions: bool) -> str:
    ...

def set_token_cache_backend(backend: object | None = None) -> None:
    """Send core token cache reads, writes, and removals to `backend`, or back to
    the core's own cache when `backend` is `None`.

    `backend` provides `read(key) -> str | None`, `write(key, token)`, and
    `remove(key)`. Each call runs on its own thread and counts as failed after
    30 seconds. At most 32 calls run at once; further calls fail without
    running. Raises `RuntimeError` when `init` has not been called.
    """
    ...

def token_cache_service_name() -> str:
    """Returns the service name the core stores cached tokens under.
    """
    ...

