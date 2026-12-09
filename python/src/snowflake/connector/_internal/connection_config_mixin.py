"""Behavioural mixin for the generated :class:`ConnectionConfig`.

The concrete :class:`~snowflake.connector.connection_config.ConnectionConfig`
dataclass is auto-generated from the Rust ``PARAM_DEFS`` registry and contains
*only* information derivable from that source (field definitions plus the
alias / name / sensitive-param tables).

Everything else — Python-only fields, the ``_extra`` bag, legacy rewrites,
application-name validation and the ``to_options`` / ``to_proto_options``
pipeline — lives here, in a hand-written mixin that the generator does not
touch.
"""

from __future__ import annotations

import os
import re
import sys
import warnings

from collections.abc import Callable, Iterable, Iterator
from dataclasses import dataclass, field, fields, replace
from typing import Any, ClassVar, TypeVar

from snowflake.connector._internal._private_key_helper import normalize_private_key
from snowflake.connector._internal.arrow_context import ArrowConverterContext
from snowflake.connector._internal.logging import get_logger
from snowflake.connector._internal.protobuf_gen.database_driver_v1_pb2 import ConfigSetting
from snowflake.connector.constants import ENV_VAR_PARTNER
from snowflake.connector.errors import ProgrammingError
from snowflake.connector.version import __version__ as _DRIVER_VERSION


logger = get_logger(__name__)


_Self = TypeVar("_Self", bound="ConnectionConfigMixin")


OptionsModifier = Callable[[dict[str, Any]], dict[str, Any]]
"""Callable applied to the options dict produced by ``ConnectionConfig.to_options``.

A modifier may mutate the dict in place and/or return a new dict.  The return
value is fed into the next modifier in the chain.  See
``snowflake.connector._internal.logout_config_mapping.logout_config_options_modifier``
for an example modifier that re-applies legacy ``LogoutConfig`` semantics.
"""


@dataclass
class ConnectionConfigMixin:
    """Python-only fields and behavioural helpers for :class:`ConnectionConfig`.

    Fields defined here are never derived from ``PARAM_DEFS`` — they're wrapper-
    specific concerns (Python runtime flags, the ``_extra`` passthrough bag,
    and so on).  Class-level constants and methods implement the algorithmic
    pieces (alias resolution, application validation, protobuf conversion)
    that would otherwise need to be regenerated on every ``PARAM_DEFS`` change.

    The concrete generated :class:`ConnectionConfig` adds the PARAM_DEFS-derived
    fields and the static lookup tables (``_ALIAS_MAP``, ``_PYTHON_TO_RUST_NAME``,
    ``_SENSITIVE_PARAMS``) on top of this mixin.
    """

    # -- Python-only fields (not in PARAM_DEFS) --------------------------------
    session_parameters: dict[str, Any] | None = None
    """Session parameters to set at connection time."""

    numpy: bool | None = None
    """Use numpy for result set processing."""

    arrow_number_to_decimal: bool | None = None
    """Convert Arrow NUMBER columns to Python Decimal."""

    force_microsecond_precision: bool | None = None
    """When true, ``fetch_arrow_*`` and ``fetch_pandas_*`` truncate timestamps to microseconds.

    Those methods use this value when the call omits ``force_microsecond_precision``.
    A per-call argument overrides it. An unset value is false.
    """

    converter_class: type[ArrowConverterContext] | None = None
    """Subclass of ``ArrowConverterContext`` that converts fetched values.

    On the row fetch path, ``deserialize(value, column)`` is called for each non-NULL value of the
    columns whose type code is in ``deserialized_types``. Default: no extra conversion.
    """

    paramstyle: str | None = None
    """PEP 249 parameter binding style."""

    autocommit: bool | None = None
    """Enable/disable autocommit at connection time."""

    mfa_callback: Callable[[], Iterator[None]] | None = None
    """Callable that returns an iterator advanced throughout connection initialization.

    Each step of the iterator runs until either the iterator is exhausted or
    ``connection_init`` finishes. Exhaustion does not fail the connect; the
    driver then waits for initialization to complete. The iterator is advanced
    for the whole init, not only while a Duo approval is pending.
    """

    open_external_browser_callback: Callable[[str], object] | None = None
    """Callable invoked with the SSO / authorize URL instead of launching the system browser.

    Applies to ``EXTERNALBROWSER`` and ``OAUTH_AUTHORIZATION_CODE``. The driver
    keeps listening for the IdP redirect while the callback runs, so the
    callback may complete the IdP login itself before returning. During
    ``connect()`` the sync connector calls it on the thread that called
    ``connect()`` and the async connector calls it on the connection's event
    loop, where it may return an awaitable. A raised exception fails the login.
    The core finishes login when either the redirect or the opener completes;
    on the async connector, if the redirect wins while an awaitable callback
    is still running, ``connect()`` returns and a later exception from that
    callback is not raised on that ``connect()``. The sync connector waits for
    the callback before returning.
    """

    timezone: str | None = None
    """Session TIMEZONE to set at connection time.

    Merged into ``session_parameters["TIMEZONE"]`` the same way the old
    connector copies ``timezone=`` onto the login session-parameter map.
    When both ``timezone`` and ``session_parameters["TIMEZONE"]`` are set,
    ``timezone`` wins.
    """

    interpolate_empty_sequences: bool | None = None
    """When True, pyformat/format binding interpolates empty param sequences so
    doubled ``%%`` in the SQL is unescaped. Default False matches the old driver.
    """

    reuse_results: bool | None = None
    """When True, ``Cursor.reset()`` keeps the current result set so a later
    fetch can re-read the same rows. ``close()`` still releases the handle.
    Default False matches the old driver.
    """

    connections_file_path: str | None = None
    """Path to the TOML file profiles are resolved from.

    Sent to the core as ``ConnectionSetOptionsRequest.connections_file_path``,
    not as a config-map setting. It overrides the standard Snowflake config
    location both for a named ``connection_name`` profile and for the default
    profile a bare ``connect(connections_file_path=...)`` falls back to.
    Stored as ``str``; :meth:`from_connection_args` coerces ``os.PathLike``
    input (e.g. ``pathlib.Path``) so the value can go straight onto the
    protobuf string field.
    """

    auto_cleanup: bool | None = None
    """Whether the connection should auto-close at interpreter shutdown via an
    ``atexit`` handler.  Python-only flag preserved for backward compatibility
    with snowflake-connector-python; never forwarded to the Rust core.  When
    ``None`` the wrapper treats it as ``True`` (legacy default)."""

    _extra: dict[str, Any] = field(default_factory=dict, repr=False)
    """Unknown kwargs forwarded to the Rust core for validation.

    Only values of the protobuf-supported scalar types (``bool``, ``int``,
    ``str``, ``float``, ``bytes``) survive the trip through
    :meth:`to_proto_options`; any other value type raises
    :class:`~snowflake.connector.errors.ProgrammingError` so misconfigurations
    fail loudly instead of being silently dropped.
    """

    _no_connection_details: bool = field(default=False, repr=False)
    """Wrapper-internal: ``True`` when ``connect()`` was called with no
    connection options other than ``connections_file_path`` (the legacy
    ``is_kwargs_empty`` condition, which a separate parameter never affects).

    Set by :meth:`from_connection_args` from the raw caller input, *before* any
    bookkeeping params (application, client_app_id, …) are injected — only the
    wrapper can observe true emptiness.  Carried to sf_core as the typed
    ``ConnectionSetOptionsRequest.no_connection_details`` field (not via the
    options map), where it drives the default-profile fallback.  The leading
    underscore keeps it out of :meth:`_all_field_names`, so it is neither
    settable via ``from_kwargs`` nor forwarded through :meth:`to_options`.
    """

    # -- Hand-written class constants -----------------------------------------
    _PYTHON_ONLY: ClassVar[frozenset[str]] = frozenset(
        {
            "session_parameters",
            "numpy",
            "converter_class",
            "arrow_number_to_decimal",
            "force_microsecond_precision",
            "paramstyle",
            "autocommit",
            "mfa_callback",
            "open_external_browser_callback",
            "timezone",
            "interpolate_empty_sequences",
            "reuse_results",
            "connections_file_path",
            "auto_cleanup",
        }
    )
    """Fields excluded from :meth:`to_options` / the core param map.

    ``connections_file_path`` is still sent to the core as
    ``ConnectionSetOptionsRequest.connections_file_path``.
    """

    _INTERNAL_PARAMS: ClassVar[frozenset[str]] = frozenset(
        {
            "client_app_id",
            "client_app_version",
        }
    )
    """Driver-identity parameters that end users must not override.

    Mirrors the old connector's treatment of ``internal_application_name`` /
    ``internal_application_version``: these identify the driver family on the
    wire (CLIENT_APP_ID / CLIENT_APP_VERSION) and are owned by the wrapper, not
    the caller. Setting them via user-facing kwargs raises ``ProgrammingError``;
    the wrapper itself assigns them through ``ConnectionConfig`` attribute
    access in :meth:`_finalize`."""

    _LEGACY_REWRITES: ClassVar[dict[str, str | tuple[str, Callable[[Any], Any]]]] = {
        # Old snowflake-connector-python CRL kwargs -> universal-driver core
        # params. Silent aliases (no DeprecationWarning). A bare string is a
        # rename; a ``(new_name, converter)`` tuple also converts the value
        # (e.g. old unit -> core unit).
        "cert_revocation_check_mode": "crl_check_mode",
        "allow_certificates_without_crl_url": "crl_allow_certificates_without_crl_url",
        "enable_crl_memory_cache": "crl_enable_memory_caching",
        "enable_crl_file_cache": "crl_enable_disk_caching",
        "crl_download_max_size": "crl_max_download_size",  # both in bytes
        "crl_connection_timeout_ms": ("crl_connection_timeout", lambda ms: round(ms / 1000)),
        "crl_read_timeout_ms": ("crl_http_timeout", lambda ms: round(ms / 1000)),
        "crl_cache_validity_hours": ("crl_validity_time", lambda h: round(h * 3600)),
        "crl_cache_removal_delay_days": (
            "crl_on_disk_cache_removal_delay",
            lambda d: int(d) * 86400,
        ),
        "crl_cache_cleanup_interval_hours": (
            "crl_cache_cleanup_interval",
            lambda h: round(h * 3600),
        ),
    }
    """Legacy parameter names -> canonical replacements (silent).

    Values are either a canonical name (pure rename) or a
    ``(canonical_name, converter)`` tuple where ``converter`` maps the old
    value/unit to the core param's unit. Applied silently in
    :meth:`from_kwargs` (no ``DeprecationWarning``)."""

    _DEPRECATED_REWRITES: ClassVar[dict[str, str]] = {
        "client_fetch_threads": "client_prefetch_threads",
        "client_request_mfa_token": "client_store_temporary_credential",
        "enable_stage_s3_privatelink_for_us_east_1": "use_s3_regional_url",
        "private_key_file_pwd": "private_key_password",
        "private_key_passphrase": "private_key_password",
        "oauth_socket_uri": "oauth_redirect_uri",
        "external_browser_timeout": "authentication_timeout",
        # Old LinuxLocalFileCache internal toggle that leaked out as a
        # connection kwarg; renames to the ``unsafe_`` form so the fan-out
        # block below can handle both names uniformly.
        "skip_file_permissions_check": "unsafe_skip_file_permissions_check",
    }
    """Deprecated parameter names -> canonical replacements.

    Each hit emits a ``DeprecationWarning``.  Unlike ``_LEGACY_REWRITES`` these
    names are not silently supported forever — they exist so users migrating
    from ``snowflake-connector-python`` get a pointer to the new name.

    ``oauth_socket_uri`` is mapped to ``oauth_redirect_uri``: the legacy
    ``snowflake-connector-python`` allowed the loopback listener to bind
    a different host/port than the URI advertised to the IdP. The
    universal core always binds the listener to ``oauth_redirect_uri``,
    so a caller still using the legacy name receives the warning and the
    value flows through under the canonical name.
    """

    _UNSUPPORTED_PARAMS: ClassVar[dict[str, str]] = {
        "client_fetch_use_mp": ("not supported; universal core uses a thread pool for chunk fetch."),
        "disable_request_pooling": (
            "not supported; there is no request-session pool to disable "
            "(HTTP keep-alive is managed by the core HTTP client)."
        ),
        "oauth_enable_refresh_tokens": (
            "not supported; the universal core always uses the refresh token "
            "returned by the IdP. Use client_store_temporary_credential to gate caching."
        ),
        "enable_crl_cache": (
            "not supported; the universal core has independent cache toggles."
            "Use enable_crl_memory_cache and enable_crl_file_cache instead"
        ),
        "dsn": "not supported; the old driver accepted dsn but never used it.",
        "session_id": (
            "not supported as a connect parameter; read connection.session_id "
            "after login for the server-assigned session id."
        ),
        "backoff_policy": (
            "not supported; configure retry_backoff_base_ms, retry_backoff_cap_ms, "
            "retry_backoff_factor, and retry_backoff_jitter instead."
        ),
        "inject_client_pause": "not supported; internal test pause is not implemented.",
        "probe_connection": "not supported; connection probing is not implemented.",
        "support_negative_year": ("not supported; the SnowSQL JSON converter this flag controlled is gone."),
        "json_result_force_utf8_decoding": ("not supported; JSON result chunks are not used (results are Arrow)."),
        "debug_arrow_chunk": "not supported; raw Arrow-chunk debug logging is not implemented.",
        "snowflake_server_dop_cap_for_file_transfer": (
            "not supported; internal PUT/GET parallelism cap is not implemented."
        ),
        "reraise_error_in_file_transfer_work_function": (
            "not supported; PUT/GET worker exceptions are not swallowed by a Python thread pool."
        ),
        "iobound_tpe_limit": ("not supported; PUT/GET parallelism is not capped by a Python IO-bound thread pool."),
        "disable_console_login": ("not supported; external browser login always requests the SSO URL from Snowflake."),
        "oauth_disable_console_login": (
            "not supported; external browser login always requests the SSO URL from Snowflake."
        ),
    }
    """Legacy kwargs that are accepted for source compatibility but have no effect."""

    _SILENTLY_IGNORED_PARAMS: ClassVar[frozenset[str]] = frozenset(
        {
            "log_imported_packages_in_telemetry",
            "log_imported_packages",
        }
    )

    _REJECTED_PARAMS: ClassVar[dict[str, str]] = {
        "password_callback": (
            "'password_callback' is not supported because the driver cannot invoke "
            "a callback during expired-password login. Change the expired password "
            "outside the driver and reconnect without password_callback."
        ),
    }

    _APPLICATION_NAME: ClassVar[str] = "PythonConnector"
    """Default application name."""

    _APPLICATION_RE: ClassVar[re.Pattern[str]] = re.compile(r"^[\w\d_]+")
    """Regex for validating application names."""

    @staticmethod
    def _detect_application() -> str | None:
        """Infer ``application`` the way snowflake-connector-python does.

        Priority: ``SF_PARTNER`` env var, then imported-module sniffing
        (streamlit, Jupyter notebook, Snowflake notebooks). Returns ``None``
        when nothing matches so the caller can fall back to PythonConnector.
        """
        if ENV_VAR_PARTNER in os.environ:
            return os.environ[ENV_VAR_PARTNER]
        if "streamlit" in sys.modules:
            return "streamlit"
        if all(jpmod in sys.modules for jpmod in ("ipykernel", "jupyter_core", "jupyter_client")):
            return "jupyter_notebook"
        if "snowbooks" in sys.modules:
            return "snowflake_notebook"
        return None

    # -- Generated-class hooks (populated by the concrete subclass) -----------
    # These ClassVars are re-declared on the generated ``ConnectionConfig`` so
    # that :meth:`from_kwargs` / :meth:`to_options` / :meth:`redacted_options`
    # can look them up via ``cls`` / ``self`` without the mixin having to know
    # the PARAM_DEFS contents.  Empty defaults keep the mixin usable in
    # isolation (tests, mypy) when no subclass is involved.
    _ALIAS_MAP: ClassVar[dict[str, str]] = {}
    """Lowercased alias -> Python field name. Populated by the generated subclass."""

    _PYTHON_TO_RUST_NAME: ClassVar[dict[str, str]] = {}
    """Python field name -> Rust canonical name. Populated by the generated subclass."""

    _SENSITIVE_PARAMS: ClassVar[frozenset[str]] = frozenset()
    """Fields that contain secrets. Populated by the generated subclass."""

    # -- Derived accessors ----------------------------------------------------
    @classmethod
    def _all_field_names(cls) -> frozenset[str]:
        """Names of every dataclass field (Python-only + PARAM_DEFS), sans the private ``_extra`` bag."""
        return frozenset(f.name for f in fields(cls) if not f.name.startswith("_"))

    # -- Factory methods ------------------------------------------------------
    @classmethod
    def from_kwargs(cls: type[_Self], **kwargs: Any) -> _Self:
        """Create a ConnectionConfig from keyword arguments.

        Resolves case-insensitive aliases, applies legacy parameter name
        rewrites, and collects unknown keys into ``_extra``.

        Raises ``ProgrammingError`` if a caller passes any of
        ``cls._INTERNAL_PARAMS`` (``client_app_id`` / ``client_app_version``).
        These identify the driver family on the wire and are wrapper-owned;
        end users must use ``application`` to label their app instead.
        """
        legacy_names = (
            cls._LEGACY_REWRITES.keys()
            | cls._DEPRECATED_REWRITES.keys()
            | {"unsafe_skip_file_permissions_check", "network_timeout", "socket_timeout"}
        )
        kwargs = {(lower if (lower := key.lower()) in legacy_names else key): value for key, value in kwargs.items()}

        def set_rewrite_default(name: str, value: Any) -> None:
            if not any(key.lower() == name for key in kwargs):
                kwargs[name] = value

        # Apply legacy rewrites first (silent — canonical replacements). A value
        # may be a bare canonical name (rename) or a ``(name, converter)`` tuple
        # that also maps the value to the core param's unit.
        for old_name, spec in cls._LEGACY_REWRITES.items():
            if old_name in kwargs:
                value = kwargs.pop(old_name)
                if isinstance(spec, tuple):
                    new_name, converter = spec
                    if value is not None:
                        value = converter(value)
                else:
                    new_name = spec
                set_rewrite_default(new_name, value)

        # Apply deprecated rewrites with a ``DeprecationWarning`` so callers
        # migrating from snowflake-connector-python see a pointer to the new
        # name.  ``stacklevel=4`` surfaces the caller of ``Connection(...)`` /
        # ``ConnectionConfig.from_kwargs(...)`` rather than this file.
        # Call chain: user code → Connection.__init__ → from_connection_args
        # → from_kwargs → warn(); 4 frames to reach user code.
        # Runs before the fan-out block below so that aliases that resolve
        # to ``unsafe_skip_file_permissions_check`` are renamed in time.
        for old_name, new_name in cls._DEPRECATED_REWRITES.items():
            if old_name in kwargs:
                value = kwargs.pop(old_name)
                warnings.warn(
                    f"{old_name!r} is deprecated; use {new_name!r} instead.",
                    DeprecationWarning,
                    stacklevel=4,
                )
                set_rewrite_default(new_name, value)

        # The old snowflake-connector-python exposed a single
        # ``unsafe_skip_file_permissions_check`` that governed BOTH the
        # config-file and the CRL-cache permission checks. The universal core version
        # splits these into two params, so fan the legacy flag out onto both
        # (silently), unless the caller set a specific one explicitly.
        if "unsafe_skip_file_permissions_check" in kwargs:
            legacy_skip = kwargs.pop("unsafe_skip_file_permissions_check")
            for target in (
                "unsafe_skip_config_file_permissions_check",
                "crl_unsafe_skip_file_permissions_check",
            ):
                set_rewrite_default(target, legacy_skip)

        # The old snowflake-connector-python exposes network_timeout (wall-clock,
        # all non-login/query operations) and socket_timeout (per-attempt socket
        # timeout) as single knobs. The universal core driver splits each concept
        # further, so fan the legacy value out onto the underlying params
        # unless the caller set a specific one explicitly. Using the legacy
        # names emits a DeprecationWarning pointing callers at the split params.
        if "network_timeout" in kwargs:
            legacy_network_timeout = kwargs.pop("network_timeout")
            if isinstance(legacy_network_timeout, str):
                try:
                    legacy_network_timeout = int(legacy_network_timeout)
                except ValueError:
                    # Keep invalid values for the usual option validation.
                    pass
            warnings.warn(
                "'network_timeout' is deprecated; use 'query_timeout' and 'request_timeout' instead.",
                DeprecationWarning,
                stacklevel=4,
            )
            for target in ("query_timeout", "request_timeout"):
                set_rewrite_default(target, legacy_network_timeout)

        if "socket_timeout" in kwargs:
            legacy_socket_timeout = kwargs.pop("socket_timeout")
            warnings.warn(
                "'socket_timeout' is deprecated; use 'connect_timeout' and 'retry_timeout' instead.",
                DeprecationWarning,
                stacklevel=4,
            )
            for target in ("connect_timeout", "retry_timeout"):
                set_rewrite_default(target, legacy_socket_timeout)

        for key in list(kwargs):
            lower_key = key.lower()
            if lower_key in cls._SILENTLY_IGNORED_PARAMS:
                kwargs.pop(key)
            elif lower_key in cls._REJECTED_PARAMS:
                raise ProgrammingError(cls._REJECTED_PARAMS[lower_key])
            elif lower_key in cls._UNSUPPORTED_PARAMS:
                reason = cls._UNSUPPORTED_PARAMS[lower_key]
                warnings.warn(
                    f"{key!r} has no effect: {reason}.",
                    DeprecationWarning,
                    stacklevel=4,
                )
                kwargs.pop(key)

        pwd_key = next((k for k in kwargs if k.lower() == "private_key_password"), None)
        if pwd_key is not None and isinstance(kwargs[pwd_key], bytes):
            try:
                kwargs[pwd_key] = kwargs[pwd_key].decode()
            except UnicodeDecodeError as err:
                raise ProgrammingError(
                    "private_key_password must be a str or UTF-8 bytes. "
                    "Decode the passphrase to a string before passing it."
                ) from err

        for key in kwargs:
            if key.lower() in cls._INTERNAL_PARAMS:
                raise ProgrammingError(
                    f"{key!r} is a wrapper-internal parameter and cannot be set "
                    f"by the caller. Use ``application`` to label your application."
                )

        # Legacy connector accepted list[str] for workload_identity_impersonation_path.
        # Rust expects a comma-separated str; coerce here before the field resolves.
        # Empty list coerces to None (same semantics as absent — legacy treats [] as falsy).
        impersonation_path_key = next((k for k in kwargs if k.lower() == "workload_identity_impersonation_path"), None)
        if impersonation_path_key is not None:
            path = kwargs[impersonation_path_key]
            if isinstance(path, list):
                kwargs[impersonation_path_key] = ",".join(str(p) for p in path) if path else None

        known_fields = cls._all_field_names()
        resolved: dict[str, Any] = {}
        extra: dict[str, Any] = {}

        for key, value in kwargs.items():
            lower_key = key.lower()
            if lower_key in known_fields:
                resolved[lower_key] = value
            elif lower_key in cls._ALIAS_MAP:
                resolved[cls._ALIAS_MAP[lower_key]] = value
            else:
                extra[key] = value

        config = cls(**resolved)
        config._extra = extra
        return config

    def _clone(self: _Self) -> _Self:
        """Return a copy that does not share ``session_parameters`` or ``_extra`` with ``self``."""
        cloned = replace(self)
        if cloned.session_parameters is not None:
            cloned.session_parameters = dict(cloned.session_parameters)
        cloned._extra = dict(cloned._extra)
        return cloned

    @classmethod
    def _finalize(
        cls: type[_Self],
        config: _Self,
        *,
        application_explicit: bool = False,
        internal_app_name: Any = None,
        internal_app_version: Any = None,
    ) -> _Self:
        """Normalize a config so ``to_options()`` can consume it.

        Used both after kwargs construction and for ``connect(config=...)``.
        Already-set ``client_app_id`` / ``client_app_version`` are kept so a
        reused SnowSQL/Snow CLI config does not fall back to the Python driver
        identity; missing identity fields still receive the same defaults as
        kwargs ``connect()``.

        * ``private_key`` - normalises RSAPrivateKey / EllipticCurvePrivateKey /
          bytes / str via :func:`normalize_private_key`.
        * ``application`` - validates against ``_APPLICATION_RE``. When omitted,
          auto-detected from ``SF_PARTNER`` or imported modules (streamlit,
          Jupyter, snowbooks), else ``_APPLICATION_NAME``. Forwarded to the
          Rust core as ``application`` (CLIENT_ENVIRONMENT.APPLICATION).
          ``client_app_id`` (CLIENT_APP_ID) stays the driver name by default
          so server-side feature gating tied to the client type keeps working;
          tools that re-host the driver (SnowSQL, Snow CLI) can override it via
          ``internal_application_name``.
        * ``internal_application_name`` / ``internal_application_version`` -
          mapped to ``client_app_id`` (CLIENT_APP_ID) and ``client_app_version``
          (CLIENT_APP_VERSION). When omitted and the fields are unset,
          ``client_app_id`` defaults to ``_APPLICATION_NAME`` and
          ``client_app_version`` defaults to the Python driver's own
          ``__version__``.
        * ``autocommit`` - type-checked (must be ``bool``), then merged into
          ``session_parameters["AUTOCOMMIT"]``.
        * ``mfa_callback`` - type-checked (must be callable).
        * ``open_external_browser_callback`` - type-checked (must be callable),
          and rejected together with ``mfa_callback``.
        * ``converter_class`` - type-checked (must be an ``ArrowConverterContext`` subclass).
        * ``timezone`` - type-checked (must be ``str``), then merged into
          ``session_parameters["TIMEZONE"]``, overwriting any TIMEZONE already
          present in ``session_parameters``.
        * ``interpolate_empty_sequences`` - type-checked (must be ``bool``).
        * ``reuse_results`` - type-checked (must be ``bool``).
        """
        if config.private_key is not None:  # type: ignore[attr-defined]
            config.private_key = normalize_private_key(config.private_key)  # type: ignore[attr-defined]

        application = config.application  # type: ignore[attr-defined]
        if application is None and not application_explicit:
            detected = cls._detect_application()
            if detected:
                application = detected
                config.application = detected  # type: ignore[attr-defined]
        if application is None or (isinstance(application, str) and not application):
            config.application = cls._APPLICATION_NAME  # type: ignore[attr-defined]
        elif isinstance(application, str):
            if not cls._APPLICATION_RE.match(application):
                raise ProgrammingError(f"Invalid application name: {application!r}")
        else:
            raise ProgrammingError(f"Invalid application parameter (must be a non-empty string): {application!r}")

        if isinstance(internal_app_name, str) and internal_app_name:
            config.client_app_id = internal_app_name  # type: ignore[attr-defined]
        elif not config.client_app_id:  # type: ignore[attr-defined]
            config.client_app_id = cls._APPLICATION_NAME  # type: ignore[attr-defined]
        if isinstance(internal_app_version, str) and internal_app_version:
            config.client_app_version = internal_app_version  # type: ignore[attr-defined]
        elif not config.client_app_version:  # type: ignore[attr-defined]
            config.client_app_version = _DRIVER_VERSION  # type: ignore[attr-defined]

        if config.autocommit is not None:
            if not isinstance(config.autocommit, bool):
                raise ProgrammingError(f"Invalid autocommit parameter: {config.autocommit!r}")
            if config.session_parameters is None:
                config.session_parameters = {}
            config.session_parameters["AUTOCOMMIT"] = str(config.autocommit).lower()

        if config.mfa_callback is not None and not callable(config.mfa_callback):
            raise ProgrammingError(f"Invalid mfa_callback parameter: {config.mfa_callback!r}. Pass a callable or None.")

        if config.open_external_browser_callback is not None:
            if not callable(config.open_external_browser_callback):
                raise ProgrammingError(
                    f"Invalid open_external_browser_callback parameter: {config.open_external_browser_callback!r}. "
                    "Pass a callable that takes the URL, or None."
                )
            if config.mfa_callback is not None:
                raise ProgrammingError(
                    "mfa_callback and open_external_browser_callback cannot be combined: they apply to different "
                    "authenticators. Pass only the one matching your authenticator."
                )

        if config.converter_class is not None:
            if not (
                isinstance(config.converter_class, type) and issubclass(config.converter_class, ArrowConverterContext)
            ):
                raise ProgrammingError(
                    f"Invalid converter_class parameter: {config.converter_class!r}. "
                    "Pass a subclass of snowflake.connector.converter.ArrowConverterContext or None."
                )
            logger.debug("using converter_class %s", config.converter_class.__qualname__)

        if config.timezone is not None:
            if not isinstance(config.timezone, str):
                raise ProgrammingError(
                    f"Invalid timezone parameter: {config.timezone!r}. "
                    "Pass an IANA timezone name as a string "
                    "(for example 'America/Los_Angeles')."
                )
            if config.session_parameters is None:
                config.session_parameters = {}
            config.session_parameters["TIMEZONE"] = config.timezone

        if config.interpolate_empty_sequences is not None and not isinstance(config.interpolate_empty_sequences, bool):
            raise ProgrammingError(
                f"Invalid interpolate_empty_sequences parameter: "
                f"{config.interpolate_empty_sequences!r}. Pass True or False."
            )

        if config.reuse_results is not None and not isinstance(config.reuse_results, bool):
            raise ProgrammingError(f"Invalid reuse_results parameter: {config.reuse_results!r}. Pass True or False.")

        return config

    @classmethod
    def from_connection_args(
        cls: type[_Self],
        connection_name: str | None = None,
        connections_file_path: str | os.PathLike[str] | None = None,
        config: _Self | None = None,
        **kwargs: Any,
    ) -> _Self:
        """Build a ConnectionConfig from Connection constructor arguments.

        Merges ``connection_name``, ``connections_file_path``, and ``**kwargs``.
        The ``config`` parameter is rejected with ``ProgrammingError`` so a
        pre-built object cannot land in ``_extra``; pass it to
        ``connect(config=...)``, which clones, overlays path fields, and runs
        :meth:`_finalize`.

        ``connections_file_path`` accepts ``str`` or any ``os.PathLike``
        (``pathlib.Path``, as the old connector typed it) and is stored as
        ``str``.
        """
        if config is not None:
            raise ProgrammingError(
                "from_connection_args() builds a ConnectionConfig from connection "
                "arguments, not from an existing config. Pass a pre-built config to "
                "connect(config=...) instead."
            )

        # Bare connect() = caller passed no connection options beyond
        # ``connections_file_path``.  This is the legacy ``is_kwargs_empty``
        # condition and the sole trigger for the default-profile fallback in
        # sf_core.  Computed from the raw caller input below.
        if connections_file_path is not None:
            connections_file_path = os.fspath(connections_file_path)

        if connection_name is not None:
            kwargs["connection_name"] = connection_name
        # Pop the ``internal_application_*`` overrides before
        # ``from_kwargs`` runs: they are wrapper-internal levers that
        # ultimately populate ``client_app_id`` / ``client_app_version``,
        # which ``_INTERNAL_PARAMS`` forbids end users from setting
        # directly.
        internal_app_name = kwargs.pop("internal_application_name", None)
        internal_app_version = kwargs.pop("internal_application_version", None)
        # Legacy ``SnowflakeConnection.__init__`` only sniffs when
        # ``"application" not in kwargs``. Keep that so ``application=None``
        # still means "use PythonConnector", not "run partner detection".
        application_explicit = any(k.lower() == "application" for k in kwargs)

        # Capture emptiness AFTER stripping wrapper-internal levers —
        # matching the old driver version ``is_kwargs_empty = not kwargs``
        # (computed before any bookkeeping injection).  ``connect(user="alice")``
        # is NOT bare and must not silently load the default profile.
        # ``connections_file_path`` is a parameter of its own in the old
        # driver too, so it never reaches ``kwargs`` and never counts here:
        # ``connect(connections_file_path=p)`` loads the default profile out
        # of ``p``.  It is folded into ``kwargs`` only after this point.
        no_connection_details = connection_name is None and not kwargs
        if connections_file_path is not None:
            kwargs["connections_file_path"] = connections_file_path
        config = cls.from_kwargs(**kwargs)

        config._no_connection_details = no_connection_details
        return cls._finalize(
            config,
            application_explicit=application_explicit,
            internal_app_name=internal_app_name,
            internal_app_version=internal_app_version,
        )

    # -- Serialisation --------------------------------------------------------
    def to_options(
        self,
        options_modifiers: Iterable[OptionsModifier] | None = None,
    ) -> dict[str, Any]:
        """Return non-None parameters for the Rust core.

        Excludes Python-only fields and maps Python field names back to
        Rust canonical names where they differ.  Includes ``_extra`` items.

        Args:
            options_modifiers: Optional iterable of callables applied to the
                options dict, in order, after it is built.  Each modifier
                receives the current dict and must return a dict (it may
                mutate the input in place).  The return value is passed to
                the next modifier.  Used to re-apply wrapper-specific
                legacy behaviour (e.g. ``LogoutConfig`` defaults & remap).
        """
        options: dict[str, Any] = {}

        for field_name in self._all_field_names():
            if field_name in self._PYTHON_ONLY:
                continue
            value = getattr(self, field_name, None)
            if value is None:
                continue
            rust_name = self._PYTHON_TO_RUST_NAME.get(field_name, field_name)
            options[rust_name] = value

        options.update(self._extra)

        if options_modifiers:
            for modifier in options_modifiers:
                options = modifier(options)
        return options

    def redacted_options(
        self,
        options_modifiers: Iterable[OptionsModifier] | None = None,
    ) -> dict[str, Any]:
        """Like ``to_options()`` but with sensitive values replaced by ``'***'``."""
        return {k: ("***" if k in self._SENSITIVE_PARAMS else v) for k, v in self.to_options(options_modifiers).items()}

    def to_proto_options(
        self,
        options_modifiers: Iterable[OptionsModifier] | None = None,
    ) -> dict[str, ConfigSetting]:
        """Convert ``to_options()`` into protobuf ``ConfigSetting`` messages.

        Raises:
            ProgrammingError: if any option value is not one of the protobuf-
                supported scalar types (``bool``, ``int``, ``str``, ``float``,
                ``bytes``).  This commonly indicates that an unsupported value
                slipped into ``_extra`` (e.g. a list, dict, or custom object);
                surface it instead of silently dropping the entry.
        """
        proto: dict[str, ConfigSetting] = {}
        for key, value in self.to_options(options_modifiers).items():
            # PathLike objects (e.g. pathlib.Path) map to str — convert before type dispatch.
            if isinstance(value, os.PathLike):
                value = str(value)
            # ``bool`` is a subclass of ``int``, so the bool branch has to come first.
            if isinstance(value, bool):
                proto[key] = ConfigSetting(bool_value=value)
            elif isinstance(value, int):
                proto[key] = ConfigSetting(int_value=value)
            elif isinstance(value, str):
                proto[key] = ConfigSetting(string_value=value)
            elif isinstance(value, float):
                proto[key] = ConfigSetting(double_value=value)
            elif isinstance(value, bytes):
                proto[key] = ConfigSetting(bytes_value=value)
            else:
                raise ProgrammingError(
                    f"Unsupported connection option type for {key!r}: "
                    f"{type(value).__name__}. Expected one of bool, int, "
                    f"str, float, or bytes."
                )
        return proto
