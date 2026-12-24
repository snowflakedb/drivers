"""
Unit tests for ConnectionConfig.
"""

import pathlib
import sys
import types
import warnings

from unittest.mock import patch

import pytest

from snowflake.connector.connection_config import ConnectionConfig
from snowflake.connector.constants import ENV_VAR_PARTNER
from snowflake.connector.errors import ProgrammingError
from tests.compatibility import IS_UNIVERSAL_DRIVER


pytestmark = pytest.mark.skipif(not IS_UNIVERSAL_DRIVER, reason="Requires universal driver")


class TestConnectionConfigDefaults:
    """Test default field values."""

    def test_all_fields_default_to_none(self):
        config = ConnectionConfig()
        assert config.account is None
        assert config.host is None
        assert config.user is None
        assert config.password is None
        assert config.database is None
        assert config.schema is None
        assert config.warehouse is None
        assert config.role is None
        assert config.numpy is None
        assert config.use_core_arrow is None
        assert config.arrow_number_to_decimal is None
        assert config.force_microsecond_precision is None
        # enable_connection_diag must default to None (not False) so that a
        # connections.toml profile setting `enable_connection_diag = true` is
        # not silently overridden by a Python-side False forwarded as Layer 1.
        assert config.enable_connection_diag is None

    def test_extra_defaults_to_empty_dict(self):
        config = ConnectionConfig()
        assert config._extra == {}


class TestFromKwargs:
    """Test ConnectionConfig.from_kwargs factory method."""

    def test_basic_fields(self):
        config = ConnectionConfig.from_kwargs(user="alice", account="acme", port=8080)
        assert config.user == "alice"
        assert config.account == "acme"
        assert config.port == 8080

    def test_case_insensitive_alias(self):
        config = ConnectionConfig.from_kwargs(HOST="myhost.example.com")
        assert config.host == "myhost.example.com"

    def test_odbc_only_dsn_keys_are_not_python_kwargs(self):
        # `SERVER` / `UID` / `PWD` are legacy ODBC DSN keys (`Snowflake.h`); the
        # legacy connector has no such kwargs, so the universal driver must not
        # accept them either — they stay unresolved in `_extra` like any unknown
        # key rather than silently populating host/user/password.
        config = ConnectionConfig.from_kwargs(SERVER="myhost.example.com", UID="bob", PWD="secret")
        assert config.host is None
        assert config.user is None
        assert config.password is None
        assert config._extra == {"SERVER": "myhost.example.com", "UID": "bob", "PWD": "secret"}

    def test_token_file_path_is_a_known_field(self):
        config = ConnectionConfig.from_kwargs(token_file_path="/tmp/pat.token")
        assert config.token_file_path == "/tmp/pat.token"
        assert "token_file_path" not in config._extra

    def test_platform_detection_timeout_seconds_is_a_known_field(self):
        config = ConnectionConfig.from_kwargs(platform_detection_timeout_seconds=0)
        assert config.platform_detection_timeout_seconds == 0
        assert "platform_detection_timeout_seconds" not in config._extra
        assert config.to_options()["platform_detection_timeout_seconds"] == 0

    @pytest.mark.parametrize("value", [45, 0])
    def test_chunk_download_read_timeout_is_a_known_field(self, value):
        config = ConnectionConfig.from_kwargs(chunk_download_read_timeout=value)
        assert config.chunk_download_read_timeout == value
        assert "chunk_download_read_timeout" not in config._extra
        assert config.to_options()["chunk_download_read_timeout"] == value

    def test_chunk_download_read_timeout_unset_is_not_forwarded(self):
        config = ConnectionConfig.from_kwargs(user="u")
        assert config.chunk_download_read_timeout is None
        assert "chunk_download_read_timeout" not in config.to_options()

    def test_unknown_keys_go_to_extra(self):
        config = ConnectionConfig.from_kwargs(user="u", custom_param="value")
        assert config.user == "u"
        assert config._extra == {"custom_param": "value"}

    def test_disable_parallel_user_prompt_uppercase_alias(self):
        # ODBC-style DSN strings deliver the key upper-cased; resolution is
        # case-insensitive, so it lands on the canonical field.
        config = ConnectionConfig.from_kwargs(DISABLE_PARALLEL_USER_PROMPT=False)
        assert config.disable_parallel_user_prompt is False

    def test_legacy_rewrite_private_key_file_pwd(self):
        with pytest.warns(DeprecationWarning, match="private_key_file_pwd"):
            config = ConnectionConfig.from_kwargs(private_key_file_pwd="secret")
        assert config.private_key_password == "secret"

    def test_legacy_rewrite_private_key_passphrase(self):
        with pytest.warns(DeprecationWarning, match="private_key_passphrase"):
            config = ConnectionConfig.from_kwargs(private_key_passphrase="secret")
        assert config.private_key_password == "secret"

    def test_legacy_rewrite_private_key_passphrase_bytes(self):
        with pytest.warns(DeprecationWarning, match="private_key_passphrase"):
            config = ConnectionConfig.from_kwargs(private_key_passphrase=b"secret")
        assert config.private_key_password == "secret"

    def test_legacy_rewrite_private_key_passphrase_does_not_override_canonical(self):
        with pytest.warns(DeprecationWarning, match="private_key_passphrase"):
            config = ConnectionConfig.from_kwargs(
                private_key_passphrase="ignored",
                private_key_password="canonical",
            )
        assert config.private_key_password == "canonical"

    def test_legacy_rewrite_external_browser_timeout(self):
        with pytest.warns(DeprecationWarning, match="external_browser_timeout"):
            config = ConnectionConfig.from_kwargs(external_browser_timeout=30)
        assert config.authentication_timeout == 30

    def test_legacy_rewrite_client_request_mfa_token(self):
        with pytest.warns(DeprecationWarning, match="client_request_mfa_token"):
            config = ConnectionConfig.from_kwargs(client_request_mfa_token=True)
        assert config.client_store_temporary_credential is True

    def test_legacy_rewrite_does_not_override_canonical(self):
        with pytest.warns(DeprecationWarning):
            config = ConnectionConfig.from_kwargs(
                client_request_mfa_token=True,
                client_store_temporary_credential=False,
            )
        assert config.client_store_temporary_credential is False

    def test_unset_client_store_temporary_credential_defaults_true(self):
        config = ConnectionConfig.from_kwargs(user="u")
        assert config.client_store_temporary_credential is True
        assert config.to_options()["client_store_temporary_credential"] is True

    def test_client_fetch_threads_maps_to_prefetch_with_warning(self):
        with pytest.warns(DeprecationWarning, match="client_fetch_threads"):
            config = ConnectionConfig.from_kwargs(client_fetch_threads=8)
        assert config.client_prefetch_threads == 8

    def test_client_fetch_threads_does_not_override_canonical(self):
        with pytest.warns(DeprecationWarning):
            config = ConnectionConfig.from_kwargs(
                client_fetch_threads=8,
                client_prefetch_threads=2,
            )
        assert config.client_prefetch_threads == 2

    def test_client_fetch_use_mp_is_dropped_with_warning(self):
        with pytest.warns(DeprecationWarning, match="client_fetch_use_mp"):
            config = ConnectionConfig.from_kwargs(user="u", client_fetch_use_mp=True)
        assert config.user == "u"
        assert "client_fetch_use_mp" not in config._extra

    def test_disable_request_pooling_is_dropped_with_warning(self):
        with pytest.warns(DeprecationWarning, match="disable_request_pooling"):
            config = ConnectionConfig.from_kwargs(user="u", disable_request_pooling=True)
        assert config.user == "u"
        assert "disable_request_pooling" not in config._extra

    def test_enable_crl_cache_is_dropped_with_warning(self):
        with pytest.warns(DeprecationWarning, match="enable_crl_cache"):
            config = ConnectionConfig.from_kwargs(user="u", enable_crl_cache=False)
        assert config.user == "u"
        assert config.crl_enable_memory_caching is True
        assert config.crl_enable_disk_caching is True
        assert "enable_crl_cache" not in config._extra

    @pytest.mark.parametrize(
        "legacy_kwarg",
        [
            "dsn",
            "session_id",
            "backoff_policy",
            "inject_client_pause",
            "probe_connection",
            "support_negative_year",
            "json_result_force_utf8_decoding",
            "debug_arrow_chunk",
            "snowflake_server_dop_cap_for_file_transfer",
            "reraise_error_in_file_transfer_work_function",
            "iobound_tpe_limit",
            "disable_console_login",
            "oauth_disable_console_login",
        ],
    )
    def test_dropped_legacy_kwargs_warn_and_are_not_forwarded(self, legacy_kwarg):
        with pytest.warns(DeprecationWarning, match=legacy_kwarg):
            config = ConnectionConfig.from_kwargs(user="u", **{legacy_kwarg: True})
        assert config.user == "u"
        assert legacy_kwarg not in config._extra

    @pytest.mark.parametrize(
        "legacy_kwarg",
        [
            "log_imported_packages_in_telemetry",
            "log_imported_packages",
        ],
    )
    def test_imported_package_logging_kwargs_are_silently_ignored(self, legacy_kwarg):
        with warnings.catch_warnings():
            warnings.simplefilter("error", DeprecationWarning)
            config = ConnectionConfig.from_kwargs(user="u", **{legacy_kwarg: True})
        assert config.user == "u"
        assert legacy_kwarg not in config._extra

    def test_password_callback_raises(self):
        with pytest.raises(ProgrammingError, match="'password_callback' is not supported"):
            ConnectionConfig.from_kwargs(user="u", password_callback=lambda: "changed")

    def test_client_session_keep_alive_kwargs(self):
        config = ConnectionConfig.from_kwargs(
            client_session_keep_alive=True,
            client_session_keep_alive_heartbeat_frequency=600,
        )
        assert config.client_session_keep_alive is True
        assert config.client_session_keep_alive_heartbeat_frequency == 600

    def test_client_session_keep_alive_upper_case_alias(self):
        config = ConnectionConfig.from_kwargs(CLIENT_SESSION_KEEP_ALIVE=True)
        assert config.client_session_keep_alive is True

    def test_enable_stage_s3_privatelink_for_us_east_1_maps_with_warning(self):
        # The reference Python connector exposes this kwarg as
        # `enable_stage_s3_privatelink_for_us_east_1`. The universal driver
        # demotes it to a deprecated alias for the canonical
        # `use_s3_regional_url` name (which matches the StageInfo field).
        with pytest.warns(DeprecationWarning, match="enable_stage_s3_privatelink_for_us_east_1"):
            config = ConnectionConfig.from_kwargs(enable_stage_s3_privatelink_for_us_east_1=True)
        assert config.use_s3_regional_url is True

    def test_use_s3_regional_url_canonical_kwarg_no_warning(self):
        with warnings.catch_warnings():
            warnings.simplefilter("error", DeprecationWarning)
            config = ConnectionConfig.from_kwargs(use_s3_regional_url=True)
        assert config.use_s3_regional_url is True

    def test_use_s3_regional_url_legacy_does_not_override_canonical(self):
        with pytest.warns(DeprecationWarning):
            config = ConnectionConfig.from_kwargs(
                enable_stage_s3_privatelink_for_us_east_1=True,
                use_s3_regional_url=False,
            )
        assert config.use_s3_regional_url is False

    def test_proxy_kwargs(self):
        config = ConnectionConfig.from_kwargs(
            proxy_host="proxy.example.com",
            proxy_port=8080,
            proxy_user="puser",
            proxy_password="ppass",
            no_proxy="internal.example.com,*.local",
        )
        assert config.proxy_host == "proxy.example.com"
        assert config.proxy_port == 8080
        assert config.proxy_user == "puser"
        assert config.proxy_password == "ppass"
        assert config.no_proxy == "internal.example.com,*.local"

    def test_proxy_legacy_url_form_kwarg(self):
        # Legacy ODBC `PROXY` URL is its own canonical param now (NOT an alias
        # of proxy_host); URL is parsed by sf_core's ProxyConfig::from_settings.
        config = ConnectionConfig.from_kwargs(PROXY="http://user:pass@proxy.example.com:8080")
        assert config.proxy == "http://user:pass@proxy.example.com:8080"

    def test_proxy_uppercase_kwargs(self):
        # Resolution is case-insensitive; ODBC DSN strings deliver UPPERCASE keys.
        config = ConnectionConfig.from_kwargs(
            PROXY_HOST="proxy.example.com",
            PROXY_PORT=8080,
            NO_PROXY="internal.example.com",
        )
        assert config.proxy_host == "proxy.example.com"
        assert config.proxy_port == 8080
        assert config.no_proxy == "internal.example.com"

    def test_odbc_only_proxy_dsn_keys_are_not_python_kwargs(self):
        # `PROXYWITHENV` / `ALLOWEMPTYPROXY` are ODBC DSN keys and `NOPROXY`
        # is not a Python kwarg, so none is applied. `PROXYWITHENV=False`
        # stays in `_extra`; `use_proxy_env` stays unset.
        config = ConnectionConfig.from_kwargs(PROXYWITHENV=False, ALLOWEMPTYPROXY=False, NOPROXY="*.corp")
        assert config.use_proxy_env is None
        assert config.allow_empty_proxy is True
        assert config.no_proxy is None
        assert config._extra == {
            "PROXYWITHENV": False,
            "ALLOWEMPTYPROXY": False,
            "NOPROXY": "*.corp",
        }


class TestFromConnectionArgs:
    """Test ConnectionConfig.from_connection_args factory method."""

    @pytest.fixture(autouse=True)
    def _isolate_application_detection(self, isolate_application_detection):
        pass

    def test_basic_kwargs(self):
        config = ConnectionConfig.from_connection_args(user="u", account="a")
        assert config.user == "u"
        assert config.account == "a"
        assert config.application == "PythonConnector"

    def test_connection_name_param(self):
        config = ConnectionConfig.from_connection_args(connection_name="myconn", user="u")
        assert config.connection_name == "myconn"

    def test_connections_file_path_param(self):
        config = ConnectionConfig.from_connection_args(connections_file_path="/path/to/file", user="u")
        assert config.connections_file_path == "/path/to/file"
        assert config._no_connection_details is False

    def test_connections_file_path_alone_is_a_bare_connect(self):
        # Legacy takes ``connections_file_path`` as its own parameter, so it never
        # lands in ``kwargs`` and never defeats ``is_kwargs_empty``: the default
        # profile is loaded out of the custom file.
        config = ConnectionConfig.from_connection_args(connections_file_path="/path/to/file")
        assert config._no_connection_details is True
        assert config.connections_file_path == "/path/to/file"

    def test_connections_file_path_with_connection_name_is_not_bare(self):
        config = ConnectionConfig.from_connection_args(connection_name="myconn", connections_file_path="/path/to/file")
        assert config._no_connection_details is False

    def test_connections_file_path_accepts_pathlib_path(self):
        # Legacy types this parameter as ``pathlib.Path | None``; the value goes
        # onto a protobuf string field, so it is coerced on the way in.
        config = ConnectionConfig.from_connection_args(connections_file_path=pathlib.Path("/path/to/file"), user="u")
        assert config.connections_file_path == str(pathlib.Path("/path/to/file"))

    def test_config_object_raises(self):
        existing = ConnectionConfig(user="u", account="a")
        with pytest.raises(ProgrammingError, match="from_connection_args"):
            ConnectionConfig.from_connection_args(config=existing)

    def test_config_object_with_kwargs_raises(self):
        existing = ConnectionConfig(user="u")
        with pytest.raises(ProgrammingError, match="from_connection_args"):
            ConnectionConfig.from_connection_args(config=existing, account="a")

    def test_config_object_with_connections_file_path_raises(self):
        existing = ConnectionConfig(user="u")
        with pytest.raises(ProgrammingError, match="from_connection_args"):
            ConnectionConfig.from_connection_args(config=existing, connections_file_path=pathlib.Path("/path/to/file"))

    def test_finalize_fills_identity_on_fresh_typed_config(self):
        from snowflake.connector.version import __version__

        config = ConnectionConfig._finalize(ConnectionConfig(user="u", account="a"))
        assert config.application == "PythonConnector"
        assert config.client_app_id == "PythonConnector"
        assert config.client_app_version == __version__

    def test_finalize_preserves_existing_identity(self):
        existing = ConnectionConfig(user="u", client_app_id="SnowSQL", client_app_version="1.2.3")
        config = ConnectionConfig._finalize(existing)
        assert config.client_app_id == "SnowSQL"
        assert config.client_app_version == "1.2.3"

    def test_application_default(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.application == "PythonConnector"

    def test_application_custom(self):
        config = ConnectionConfig.from_connection_args(user="u", application="MyApp")
        assert config.application == "MyApp"

    def test_application_empty_string_defaults(self):
        config = ConnectionConfig.from_connection_args(user="u", application="")
        assert config.application == "PythonConnector"

    def test_application_none_defaults(self):
        config = ConnectionConfig.from_connection_args(user="u", application=None)
        assert config.application == "PythonConnector"

    def test_application_invalid_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid application name"):
            ConnectionConfig.from_connection_args(user="u", application="!invalid")

    def test_application_non_string_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid application parameter"):
            ConnectionConfig.from_connection_args(user="u", application=123)

    def test_application_dotted_name_accepted(self):
        config = ConnectionConfig.from_connection_args(user="u", application="SNOWCLI.STAGE.COPY")
        assert config.application == "SNOWCLI.STAGE.COPY"

    def test_application_from_sf_partner_env(self, isolate_application_detection):
        isolate_application_detection.setenv(ENV_VAR_PARTNER, "PartnerApp")
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.application == "PartnerApp"

    def test_bare_connect_detection_overrides_default_profile_application(self, isolate_application_detection):
        # Deliberate UD vs legacy divergence (BehaviorDifferences.yaml #59):
        # detection still writes ``application`` on a truly bare ``connect()``,
        # so the Rust resolver prefers it over a saved default profile.
        isolate_application_detection.setenv(ENV_VAR_PARTNER, "PartnerApp")
        config = ConnectionConfig.from_connection_args()
        assert config._no_connection_details is True
        assert config.application == "PartnerApp"

    def test_application_none_ignores_sf_partner(self, isolate_application_detection):
        isolate_application_detection.setenv(ENV_VAR_PARTNER, "PartnerApp")
        config = ConnectionConfig.from_connection_args(user="u", application=None)
        assert config.application == "PythonConnector"

    def test_explicit_application_wins_over_sf_partner(self, isolate_application_detection):
        isolate_application_detection.setenv(ENV_VAR_PARTNER, "PartnerApp")
        config = ConnectionConfig.from_connection_args(user="u", application="MyApp")
        assert config.application == "MyApp"

    def test_application_from_streamlit_module(self, isolate_application_detection):
        isolate_application_detection.setitem(sys.modules, "streamlit", types.ModuleType("streamlit"))
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.application == "streamlit"

    def test_application_from_jupyter_modules(self, isolate_application_detection):
        for name in ("ipykernel", "jupyter_core", "jupyter_client"):
            isolate_application_detection.setitem(sys.modules, name, types.ModuleType(name))
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.application == "jupyter_notebook"

    def test_application_from_snowbooks_module(self, isolate_application_detection):
        isolate_application_detection.setitem(sys.modules, "snowbooks", types.ModuleType("snowbooks"))
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.application == "snowflake_notebook"

    def test_client_app_id_defaults_to_driver_name(self):
        """CLIENT_APP_ID should stay as the driver name regardless of the
        user-supplied ``application`` — the user's value remains in
        ``application`` (CLIENT_ENVIRONMENT.APPLICATION on the wire)."""
        config = ConnectionConfig.from_connection_args(user="u", application="MyApp")
        assert config.client_app_id == "PythonConnector"
        assert config.application == "MyApp"

    def test_client_app_id_kwarg_rejected(self):
        """End users must not be able to override CLIENT_APP_ID. Mirrors the
        old connector's treatment of ``internal_application_name``."""
        with pytest.raises(ProgrammingError, match="wrapper-internal parameter"):
            ConnectionConfig.from_connection_args(user="u", client_app_id="EvilApp")

    def test_client_app_version_kwarg_rejected(self):
        """End users must not be able to override CLIENT_APP_VERSION. Mirrors
        the old connector's treatment of ``internal_application_version``."""
        with pytest.raises(ProgrammingError, match="wrapper-internal parameter"):
            ConnectionConfig.from_connection_args(user="u", client_app_version="9.9.9")

    def test_internal_application_name_overrides_client_app_id(self):
        config = ConnectionConfig.from_connection_args(user="u", internal_application_name="SnowSQL")
        assert config.client_app_id == "SnowSQL"

    def test_internal_application_version_overrides_client_app_version(self):
        config = ConnectionConfig.from_connection_args(user="u", internal_application_version="1.2.3")
        assert config.client_app_version == "1.2.3"

    def test_client_app_version_defaults_to_driver_version(self):
        """When ``internal_application_version`` is omitted, ``client_app_version``
        falls back to the Python driver's own ``__version__`` — matching the
        old connector's wire behaviour."""
        from snowflake.connector.version import __version__

        config = ConnectionConfig.from_connection_args(user="u")
        assert config.client_app_version == __version__

    def test_internal_application_name_popped_from_extra(self):
        """internal_application_name is consumed by from_connection_args and
        must not leak into ``_extra`` (otherwise it would reach the Rust core
        as an unknown parameter)."""
        config = ConnectionConfig.from_connection_args(user="u", internal_application_name="SnowSQL")
        assert "internal_application_name" not in config._extra

    def test_internal_application_version_popped_from_extra(self):
        config = ConnectionConfig.from_connection_args(user="u", internal_application_version="1.2.3")
        assert "internal_application_version" not in config._extra

    def test_autocommit_true_injects_session_parameter(self):
        config = ConnectionConfig.from_connection_args(user="u", autocommit=True)
        assert config.session_parameters["AUTOCOMMIT"] == "true"

    def test_autocommit_false_injects_session_parameter(self):
        config = ConnectionConfig.from_connection_args(user="u", autocommit=False)
        assert config.session_parameters["AUTOCOMMIT"] == "false"

    def test_autocommit_none_does_not_inject(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.session_parameters is None

    def test_autocommit_non_bool_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid autocommit parameter"):
            ConnectionConfig.from_connection_args(user="u", autocommit=1)

    def test_mfa_callback_is_retained(self):
        def callback():
            return iter(())

        config = ConnectionConfig.from_connection_args(user="u", mfa_callback=callback)
        assert config.mfa_callback is callback

    def test_mfa_callback_non_callable_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid mfa_callback parameter"):
            ConnectionConfig.from_connection_args(user="u", mfa_callback="not callable")

    def test_open_external_browser_callback_is_retained(self):
        def callback(url):
            return None

        config = ConnectionConfig.from_connection_args(user="u", open_external_browser_callback=callback)
        assert config.open_external_browser_callback is callback
        assert "open_external_browser_callback" not in config.to_options()

    def test_open_external_browser_callback_non_callable_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid open_external_browser_callback parameter"):
            ConnectionConfig.from_connection_args(user="u", open_external_browser_callback="not callable")

    def test_open_external_browser_callback_with_mfa_callback_raises(self):
        with pytest.raises(
            ProgrammingError, match="mfa_callback and open_external_browser_callback cannot be combined"
        ):
            ConnectionConfig.from_connection_args(
                user="u", mfa_callback=lambda: iter(()), open_external_browser_callback=lambda url: None
            )

    def test_timezone_injects_session_parameter(self):
        config = ConnectionConfig.from_connection_args(user="u", timezone="America/Los_Angeles")
        assert config.timezone == "America/Los_Angeles"
        assert config.session_parameters["TIMEZONE"] == "America/Los_Angeles"

    def test_timezone_overwrites_session_parameters_timezone(self):
        config = ConnectionConfig.from_connection_args(
            user="u",
            timezone="UTC",
            session_parameters={"TIMEZONE": "America/New_York", "QUERY_TAG": "keep"},
        )
        assert config.session_parameters["TIMEZONE"] == "UTC"
        assert config.session_parameters["QUERY_TAG"] == "keep"

    def test_timezone_none_does_not_inject(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.timezone is None
        assert config.session_parameters is None

    def test_timezone_non_str_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid timezone parameter"):
            ConnectionConfig.from_connection_args(user="u", timezone=1)

    def test_interpolate_empty_sequences_true(self):
        config = ConnectionConfig.from_connection_args(user="u", interpolate_empty_sequences=True)
        assert config.interpolate_empty_sequences is True

    def test_interpolate_empty_sequences_defaults_to_none(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.interpolate_empty_sequences is None

    def test_interpolate_empty_sequences_non_bool_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid interpolate_empty_sequences parameter"):
            ConnectionConfig.from_connection_args(user="u", interpolate_empty_sequences=1)

    def test_reuse_results_true(self):
        config = ConnectionConfig.from_connection_args(user="u", reuse_results=True)
        assert config.reuse_results is True

    def test_reuse_results_defaults_to_none(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.reuse_results is None

    def test_reuse_results_non_bool_raises(self):
        with pytest.raises(ProgrammingError, match="Invalid reuse_results parameter"):
            ConnectionConfig.from_connection_args(user="u", reuse_results=1)

    def test_private_key_normalization(self):
        """Private key is normalized via normalize_private_key."""
        with patch(
            "snowflake.connector._internal.connection_config_mixin.normalize_private_key",
            return_value="normalized",
        ):
            config = ConnectionConfig.from_connection_args(user="u", private_key="raw_key")
        assert config.private_key == "normalized"


class TestToOptions:
    """Test to_options method."""

    def test_excludes_none_values(self):
        config = ConnectionConfig(user="u")
        opts = config.to_options()
        assert "account" not in opts
        assert "user" in opts

    def test_enable_connection_diag_not_forwarded_when_unset(self):
        # enable_connection_diag must default to None (not False) so that a
        # connections.toml profile `enable_connection_diag = true` is not
        # silently overridden by a Python-side False sent as a Layer-1 option.
        config = ConnectionConfig(user="u")
        opts = config.to_options()
        assert "enable_connection_diag" not in opts

    def test_enable_connection_diag_forwarded_when_explicitly_set(self):
        config = ConnectionConfig(user="u", enable_connection_diag=True)
        opts = config.to_options()
        assert opts["enable_connection_diag"] is True

    def test_excludes_python_only(self):
        config = ConnectionConfig(
            user="u",
            numpy=True,
            arrow_number_to_decimal=True,
            force_microsecond_precision=True,
            timezone="UTC",
            interpolate_empty_sequences=True,
            reuse_results=True,
        )
        opts = config.to_options()
        assert "numpy" not in opts
        assert "arrow_number_to_decimal" not in opts
        assert "force_microsecond_precision" not in opts
        assert "timezone" not in opts
        assert "interpolate_empty_sequences" not in opts
        assert "reuse_results" not in opts

    def test_use_core_arrow_is_forwarded(self):
        assert ConnectionConfig(user="u", use_core_arrow=True).to_options()["use_core_arrow"] is True
        assert ConnectionConfig(user="u", use_core_arrow=False).to_options()["use_core_arrow"] is False
        assert "use_core_arrow" not in ConnectionConfig(user="u").to_options()

    def test_maps_python_to_rust_name(self):
        config = ConnectionConfig(passcode_in_password=True)
        opts = config.to_options()
        assert "passcodeInPassword" in opts
        assert "passcode_in_password" not in opts

    def test_client_session_keep_alive_forwarded(self):
        config = ConnectionConfig(
            client_session_keep_alive=True,
            client_session_keep_alive_heartbeat_frequency=1200,
        )
        opts = config.to_options()
        assert opts["CLIENT_SESSION_KEEP_ALIVE"] is True
        assert opts["CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY"] == 1200

    def test_client_session_keep_alive_defaults(self):
        config = ConnectionConfig()
        opts = config.to_options()
        assert "CLIENT_SESSION_KEEP_ALIVE" not in opts
        assert "CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY" not in opts

    def test_proxy_fields_forwarded_with_canonical_names(self):
        config = ConnectionConfig(
            proxy_host="proxy.example.com",
            proxy_port=8080,
            proxy_user="puser",
            proxy_password="ppass",
            no_proxy="internal.example.com",
        )
        opts = config.to_options()
        # Python field names equal Rust canonical names for proxy_*; no remap.
        assert opts["proxy_host"] == "proxy.example.com"
        assert opts["proxy_port"] == 8080
        assert opts["proxy_user"] == "puser"
        assert opts["proxy_password"] == "ppass"
        assert opts["no_proxy"] == "internal.example.com"

    def test_proxy_fields_omitted_when_unset(self):
        config = ConnectionConfig(user="u")
        opts = config.to_options()
        for key in ("proxy", "proxy_host", "proxy_port", "proxy_user", "proxy_password", "no_proxy"):
            assert key not in opts

    def test_proxy_url_form_forwarded(self):
        # Legacy ODBC `proxy` URL is forwarded as its own option; sf_core
        # parses it and merges with individual fields when both are present.
        config = ConnectionConfig(proxy="http://user:pass@proxy.example.com:8080")
        opts = config.to_options()
        assert opts["proxy"] == "http://user:pass@proxy.example.com:8080"

    def test_omitted_use_proxy_env_is_not_forwarded(self):
        for config in (ConnectionConfig(), ConnectionConfig.from_kwargs()):
            assert config.use_proxy_env is None
            assert "use_proxy_env" not in config.to_options()
        assert ConnectionConfig().to_options()["allow_empty_proxy"] is True

    def test_explicit_true_use_proxy_env_forwards_true(self):
        for config in (
            ConnectionConfig(use_proxy_env=True),
            ConnectionConfig.from_kwargs(use_proxy_env=True),
        ):
            assert config.to_options()["use_proxy_env"] is True

    def test_explicit_false_use_proxy_env_forwards_false(self):
        for config in (
            ConnectionConfig(use_proxy_env=False),
            ConnectionConfig.from_kwargs(use_proxy_env=False),
        ):
            assert config.to_options()["use_proxy_env"] is False

    def test_includes_extra(self):
        config = ConnectionConfig(user="u")
        config._extra = {"custom_param": "value"}
        opts = config.to_options()
        assert opts["custom_param"] == "value"

    def test_disable_parallel_user_prompt_default_forwarded(self):
        # Defaults to True (prompt-lock serialization on) and is forwarded so
        # sf_core sees the explicit choice rather than relying on its own default.
        config = ConnectionConfig()
        opts = config.to_options()
        assert opts["disable_parallel_user_prompt"] is True

    def test_disable_parallel_user_prompt_explicit_false_forwarded(self):
        config = ConnectionConfig(disable_parallel_user_prompt=False)
        opts = config.to_options()
        assert opts["disable_parallel_user_prompt"] is False


class TestRedactedOptions:
    """Test redacted_options method."""

    def test_sensitive_fields_redacted(self):
        config = ConnectionConfig(user="u", password="secret", token="tok")
        opts = config.redacted_options()
        assert opts["password"] == "***"
        assert opts["token"] == "***"
        assert opts["user"] == "u"

    def test_proxy_password_redacted_but_other_proxy_fields_visible(self):
        config = ConnectionConfig(
            proxy_host="proxy.example.com",
            proxy_user="puser",
            proxy_password="ppass",
        )
        opts = config.redacted_options()
        assert opts["proxy_host"] == "proxy.example.com"
        assert opts["proxy_user"] == "puser"
        assert opts["proxy_password"] == "***"

    def test_proxy_url_redacted_because_may_contain_creds(self):
        # The legacy `proxy` URL may embed `user:pass@host:port`; the field
        # is marked sensitive in sf_core's param registry and must redact in
        # log output.
        config = ConnectionConfig(proxy="http://user:pass@proxy.example.com:8080")
        opts = config.redacted_options()
        assert opts["proxy"] == "***"


class TestToProtoOptions:
    """Test to_proto_options method."""

    def test_string_value(self):
        config = ConnectionConfig(user="alice")
        proto = config.to_proto_options()
        assert proto["user"].string_value == "alice"

    def test_int_value(self):
        config = ConnectionConfig(port=8080)
        proto = config.to_proto_options()
        assert proto["port"].int_value == 8080

    def test_bool_value(self):
        config = ConnectionConfig(passcode_in_password=True)
        proto = config.to_proto_options()
        assert proto["passcodeInPassword"].bool_value is True

    def test_excludes_python_only(self):
        config = ConnectionConfig(numpy=True, timezone="UTC", interpolate_empty_sequences=True, reuse_results=True)
        proto = config.to_proto_options()
        assert "numpy" not in proto
        assert "timezone" not in proto
        assert "interpolate_empty_sequences" not in proto
        assert "reuse_results" not in proto


class TestClassVariables:
    """Test class-level metadata."""

    def test_alias_map_holds_only_legacy_connector_kwarg_spellings(self):
        # `_ALIAS_MAP` is generated from the `Python`-scoped aliases in
        # sf_params_spec, so it is the wrapper's whole extra-spelling surface. Each
        # entry must be a spelling the legacy snowflake-connector-python actually
        # accepted (`DEFAULT_CONFIGURATION`) or the Rust canonical name where it
        # differs from the Python field name — never an ODBC DSN key or a
        # UD-invented shorthand, so the universal driver is no more lenient than
        # the connector it replaces.
        assert ConnectionConfig._ALIAS_MAP == {
            # legacy kwarg -> renamed field
            "enable_retry_reason_in_query_response": "include_retry_reason",
            # legacy kwarg -> renamed field
            "enable_stage_s3_privatelink_for_us_east_1": "use_s3_regional_url",
            # Rust canonical camelCase -> snake_case Python field
            "passcodeinpassword": "passcode_in_password",
            # legacy kwarg -> renamed field
            "private_key_file_pwd": "private_key_password",
            # connector kwarg -> canonical field
            "workload_identity_host": "wif_host",
        }

    def test_alias_map_excludes_odbc_dsn_keys(self):
        # Guard against the pre-scoping state, where globally-registered ODBC DSN
        # spellings leaked into the generated Python alias map.
        for odbc_key in ("server", "uid", "pwd", "noproxy", "proxywithenv", "allowemptyproxy"):
            assert odbc_key not in ConnectionConfig._ALIAS_MAP

    def test_proxy_is_distinct_canonical_param_not_alias_of_proxy_host(self):
        # `PROXY` (legacy ODBC URL form) and `proxy_host` (legacy Python
        # hostname) have *different* value formats, so `proxy` must not be
        # an alias of `proxy_host`. They are merged later in sf_core's
        # `ProxyConfig::from_settings`.
        assert "proxy" not in ConnectionConfig._ALIAS_MAP

    def test_sensitive_params(self):
        assert "password" in ConnectionConfig._SENSITIVE_PARAMS
        assert "private_key" in ConnectionConfig._SENSITIVE_PARAMS
        assert "token" in ConnectionConfig._SENSITIVE_PARAMS
        assert "external_session_id" in ConnectionConfig._SENSITIVE_PARAMS
        # Both proxy_password (separate field) and proxy (URL may embed creds)
        # must be redacted.
        assert "proxy_password" in ConnectionConfig._SENSITIVE_PARAMS
        assert "proxy" in ConnectionConfig._SENSITIVE_PARAMS

    def test_python_only_fields(self):
        assert "numpy" in ConnectionConfig._PYTHON_ONLY
        assert "use_core_arrow" not in ConnectionConfig._PYTHON_ONLY
        assert "arrow_number_to_decimal" in ConnectionConfig._PYTHON_ONLY
        assert "force_microsecond_precision" in ConnectionConfig._PYTHON_ONLY
        assert "session_parameters" in ConnectionConfig._PYTHON_ONLY
        assert "autocommit" in ConnectionConfig._PYTHON_ONLY
        assert "mfa_callback" in ConnectionConfig._PYTHON_ONLY
        assert "open_external_browser_callback" in ConnectionConfig._PYTHON_ONLY
        assert "timezone" in ConnectionConfig._PYTHON_ONLY
        assert "interpolate_empty_sequences" in ConnectionConfig._PYTHON_ONLY
        assert "reuse_results" in ConnectionConfig._PYTHON_ONLY

    def test_all_fields_superset_of_python_only(self):
        assert ConnectionConfig._PYTHON_ONLY.issubset(ConnectionConfig._all_field_names())


class TestUnsafeSkipFilePermissionsCheck:
    """Tests for the unsafe_skip_config_file_permissions_check connection parameter."""

    def test_default_is_false(self):
        config = ConnectionConfig()
        assert config.unsafe_skip_config_file_permissions_check is False

    def test_accepted_from_kwargs(self):
        config = ConnectionConfig.from_kwargs(unsafe_skip_config_file_permissions_check=True)
        assert config.unsafe_skip_config_file_permissions_check is True

    def test_included_in_proto_options(self):
        config = ConnectionConfig.from_kwargs(unsafe_skip_config_file_permissions_check=True)
        opts = config.to_proto_options()
        assert "unsafe_skip_config_file_permissions_check" in opts
        assert opts["unsafe_skip_config_file_permissions_check"].bool_value is True

    def test_false_value_included_in_proto_options(self):
        config = ConnectionConfig.from_kwargs(unsafe_skip_config_file_permissions_check=False)
        opts = config.to_proto_options()
        assert "unsafe_skip_config_file_permissions_check" in opts
        assert opts["unsafe_skip_config_file_permissions_check"].bool_value is False


class TestLegacySkipFilePermissionsCheck:
    """Tests for the bare skip_file_permissions_check legacy connection kwarg."""

    def test_fans_out_to_both_new_params_with_warning(self):
        with pytest.warns(DeprecationWarning, match="unsafe_skip_file_permissions_check"):
            config = ConnectionConfig.from_kwargs(skip_file_permissions_check=True)
        assert config.unsafe_skip_config_file_permissions_check is True
        assert config.crl_unsafe_skip_file_permissions_check is True

    def test_false_value_fans_out_with_warning(self):
        with pytest.warns(DeprecationWarning, match="unsafe_skip_file_permissions_check"):
            config = ConnectionConfig.from_kwargs(skip_file_permissions_check=False)
        assert config.unsafe_skip_config_file_permissions_check is False
        assert config.crl_unsafe_skip_file_permissions_check is False

    def test_explicit_new_param_wins_over_legacy(self):
        with pytest.warns(DeprecationWarning):
            config = ConnectionConfig.from_kwargs(
                skip_file_permissions_check=True,
                unsafe_skip_config_file_permissions_check=False,
            )
        assert config.unsafe_skip_config_file_permissions_check is False
        assert config.crl_unsafe_skip_file_permissions_check is True

    def test_not_forwarded_to_extra(self):
        with pytest.warns(DeprecationWarning):
            config = ConnectionConfig.from_kwargs(skip_file_permissions_check=True)
        assert "skip_file_permissions_check" not in config._extra


class TestLegacyNetworkAndSocketTimeout:
    """Tests for the legacy network_timeout / socket_timeout connection kwargs."""

    def test_network_timeout_fans_out_with_warning(self):
        with pytest.warns(DeprecationWarning, match="network_timeout"):
            config = ConnectionConfig.from_kwargs(network_timeout=45)
        assert config.query_timeout == 45
        assert config.request_timeout == 45

    def test_socket_timeout_maps_only_to_connect_timeout_with_warning(self):
        with pytest.warns(
            DeprecationWarning, match=r"^'socket_timeout' is deprecated; use 'connect_timeout' instead\.$"
        ):
            config = ConnectionConfig.from_kwargs(socket_timeout=120)
        assert config.connect_timeout == 120
        assert config.retry_timeout is None
        assert "retry_timeout" not in config.to_proto_options()

    def test_explicit_new_param_wins_over_network_timeout(self):
        with pytest.warns(DeprecationWarning, match="network_timeout"):
            config = ConnectionConfig.from_kwargs(network_timeout=45, request_timeout=60)
        assert config.query_timeout == 45
        assert config.request_timeout == 60

    @pytest.mark.parametrize("network_timeout", [600, "600"])
    def test_longer_network_timeout_sets_query_and_request_timeouts(self, network_timeout):
        with pytest.warns(
            DeprecationWarning,
            match="'network_timeout' is deprecated; use 'query_timeout' and 'request_timeout' instead.",
        ):
            config = ConnectionConfig.from_kwargs(network_timeout=network_timeout)
        assert config.query_timeout == 600
        assert config.request_timeout == 600

    def test_explicit_new_param_wins_over_socket_timeout(self):
        with pytest.warns(DeprecationWarning, match="socket_timeout"):
            config = ConnectionConfig.from_kwargs(socket_timeout=30, connect_timeout=10)
        assert config.connect_timeout == 10
        assert config.retry_timeout is None

    def test_network_timeout_not_forwarded_to_extra(self):
        with pytest.warns(DeprecationWarning, match="network_timeout"):
            config = ConnectionConfig.from_kwargs(network_timeout=45)
        assert "network_timeout" not in config._extra

    def test_socket_timeout_not_forwarded_to_extra(self):
        with pytest.warns(DeprecationWarning, match="socket_timeout"):
            config = ConnectionConfig.from_kwargs(socket_timeout=30)
        assert "socket_timeout" not in config._extra

    def test_both_legacy_params_together_emit_two_warnings(self):
        with pytest.warns(DeprecationWarning) as record:
            config = ConnectionConfig.from_kwargs(network_timeout=45, socket_timeout=30)
        messages = [str(w.message) for w in record]
        assert any("network_timeout" in m for m in messages)
        assert any("socket_timeout" in m for m in messages)
        assert config.query_timeout == 45
        assert config.request_timeout == 45
        assert config.connect_timeout == 30
        assert config.retry_timeout is None

    def test_network_timeout_explicit_query_timeout_wins(self):
        with pytest.warns(DeprecationWarning, match="network_timeout"):
            config = ConnectionConfig.from_kwargs(network_timeout=45, query_timeout=60)
        assert config.query_timeout == 60
        assert config.request_timeout == 45


@pytest.mark.parametrize(
    "legacy_kwargs, target, explicit_value",
    [
        ({"crl_cache_validity_hours": 1}, "CRL_VALIDITY_TIME", 120),
        ({"external_browser_timeout": 90}, "Authentication_Timeout", 30),
        ({"skip_file_permissions_check": True}, "Unsafe_Skip_Config_File_Permissions_Check", False),
        ({"unsafe_skip_file_permissions_check": True}, "CRL_UNSAFE_SKIP_FILE_PERMISSIONS_CHECK", False),
        ({"network_timeout": 600}, "Query_Timeout", 30),
        ({"network_timeout": 600}, "REQUEST_TIMEOUT", 60),
        ({"socket_timeout": 30}, "CONNECT_TIMEOUT", 10),
    ],
)
def test_legacy_rewrites_preserve_explicit_mixed_case_kwargs(legacy_kwargs, target, explicit_value):
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", DeprecationWarning)
        config = ConnectionConfig.from_kwargs(**legacy_kwargs, **{target: explicit_value})
    assert getattr(config, target.lower()) == explicit_value


@pytest.mark.parametrize(
    "older_name, older_value",
    [("skip_file_permissions_check", True), ("Skip_File_Permissions_Check", False)],
)
def test_chained_file_permissions_rewrite_consumes_mixed_case_sources(older_name, older_value):
    with pytest.warns(DeprecationWarning, match="unsafe_skip_file_permissions_check"):
        config = ConnectionConfig.from_kwargs(
            **{older_name: older_value},
            UNSAFE_SKIP_FILE_PERMISSIONS_CHECK=True,
        )
    options = config.to_options()
    assert options["unsafe_skip_config_file_permissions_check"] is True
    assert options["crl_unsafe_skip_file_permissions_check"] is True
    assert "UNSAFE_SKIP_FILE_PERMISSIONS_CHECK" not in options


@pytest.mark.parametrize("network_timeout", ["600", 600])
def test_uppercase_network_timeout_sets_query_and_request_timeouts(network_timeout):
    with pytest.warns(DeprecationWarning, match="network_timeout"):
        config = ConnectionConfig.from_kwargs(NETWORK_TIMEOUT=network_timeout)
    assert config.query_timeout == 600
    assert config.request_timeout == 600


class TestBrowserRedirectPort:
    """``browser_redirect_port`` is a Python connection parameter."""

    def test_unset_by_default(self):
        config = ConnectionConfig.from_connection_args(user="u")
        assert config.browser_redirect_port is None
        assert "browser_redirect_port" not in config.to_options()

    @pytest.mark.parametrize("port", [0, 8085, 65535])
    def test_kwarg_is_forwarded_to_core(self, port):
        config = ConnectionConfig.from_connection_args(user="u", browser_redirect_port=port)
        assert config.browser_redirect_port == port
        assert config.to_options()["browser_redirect_port"] == port
        assert "browser_redirect_port" not in config._extra

    def test_env_var_is_not_read_by_the_wrapper(self, monkeypatch):
        # The core reads SF_AUTH_SOCKET_PORT below connection profiles, so the
        # wrapper must not turn it into an explicit setting.
        monkeypatch.setenv("SF_AUTH_SOCKET_PORT", "8085")
        config = ConnectionConfig.from_connection_args(user="u")
        assert "browser_redirect_port" not in config.to_options()

    @pytest.mark.parametrize("port", [-1, 65536, 2**63, "8085", 8085.0, True])
    def test_invalid_kwarg_raises(self, port):
        with pytest.raises(ProgrammingError, match="browser_redirect_port"):
            ConnectionConfig.from_connection_args(user="u", browser_redirect_port=port)

    def test_invalid_port_in_prebuilt_config_raises(self):
        with pytest.raises(ProgrammingError, match="browser_redirect_port"):
            ConnectionConfig._finalize(ConnectionConfig(user="u", browser_redirect_port=70000))
