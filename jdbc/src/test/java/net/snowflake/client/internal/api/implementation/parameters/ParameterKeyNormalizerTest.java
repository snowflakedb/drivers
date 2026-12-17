package net.snowflake.client.internal.api.implementation.parameters;

import static org.junit.jupiter.api.Assertions.assertAll;
import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;

class ParameterKeyNormalizerTest {

  @Test
  void shouldMapLegacyDatabase() {
    assertEquals("database", ParameterKeyNormalizer.normalize("db"));
  }

  @Test
  void shouldMapLegacyPrivateKey() {
    assertEquals("private_key", ParameterKeyNormalizer.normalize("privateKey"));
  }

  @Test
  void shouldMapLegacyOktaUsername() {
    assertEquals("okta_username", ParameterKeyNormalizer.normalize("oktausername"));
  }

  @Test
  void shouldMapLegacyLoginTimeout() {
    assertEquals("login_timeout", ParameterKeyNormalizer.normalize("loginTimeout"));
  }

  @Test
  void shouldMapLegacyBrowserResponseTimeout() {
    assertEquals(
        "authentication_timeout", ParameterKeyNormalizer.normalize("BROWSER_RESPONSE_TIMEOUT"));
  }

  @Test
  void shouldMapLegacyDisableSamlUrlCheck() {
    assertEquals("disable_saml_url_check", ParameterKeyNormalizer.normalize("disableSamlURLCheck"));
  }

  @Test
  void shouldNormalizeCaseInsensitively() {
    assertEquals("login_timeout", ParameterKeyNormalizer.normalize("LOGINTIMEOUT"));
    assertEquals("okta_username", ParameterKeyNormalizer.normalize("OktaUserName"));
  }

  @Test
  void shouldMapLegacyWorkloadIdentityProperties() {
    assertEquals(
        "workload_identity_provider", ParameterKeyNormalizer.normalize("workloadIdentityProvider"));
    assertEquals(
        "workload_identity_entra_resource",
        ParameterKeyNormalizer.normalize("workloadIdentityEntraResource"));
    assertEquals(
        "workload_identity_impersonation_path",
        ParameterKeyNormalizer.normalize("workloadIdentityImpersonationPath"));
    assertEquals(
        "workload_identity_aws_use_outbound_token",
        ParameterKeyNormalizer.normalize("WORKLOADIDENTITYAWSUSEOUTBOUNDTOKEN"));
  }

  @Test
  void shouldMapLegacyOauthProperties() {
    assertEquals("oauth_client_id", ParameterKeyNormalizer.normalize("oauthClientId"));
    assertEquals("oauth_client_secret", ParameterKeyNormalizer.normalize("oauthClientSecret"));
    assertEquals(
        "oauth_authorization_url", ParameterKeyNormalizer.normalize("oauthAuthorizationUrl"));
    assertEquals(
        "oauth_token_request_url", ParameterKeyNormalizer.normalize("oauthTokenRequestUrl"));
    assertEquals("oauth_redirect_uri", ParameterKeyNormalizer.normalize("oauthRedirectUri"));
    assertEquals("oauth_scope", ParameterKeyNormalizer.normalize("oauthScope"));
  }

  @Test
  void shouldLeaveUnknownKeysUnchanged() {
    assertEquals("authenticator", ParameterKeyNormalizer.normalize("authenticator"));
    assertEquals(
        "GCS_USE_DOWNSCOPED_CREDENTIAL",
        ParameterKeyNormalizer.normalize("GCS_USE_DOWNSCOPED_CREDENTIAL"));
  }

  @Test
  void shouldLeaveLegacyMillisecondTimeoutKeysUnchanged() {
    assertAll(
        () ->
            assertEquals(
                "HTTP_CLIENT_CONNECTION_TIMEOUT",
                ParameterKeyNormalizer.normalize("HTTP_CLIENT_CONNECTION_TIMEOUT")),
        () ->
            assertEquals(
                "HTTP_CLIENT_SOCKET_TIMEOUT",
                ParameterKeyNormalizer.normalize("HTTP_CLIENT_SOCKET_TIMEOUT")),
        () -> assertEquals("networkTimeout", ParameterKeyNormalizer.normalize("networkTimeout")));
  }

  @Test
  void shouldNotAliasClientStoreTemporaryCredential() {
    // sf_core already aliases this key, so the normalizer must leave it untouched (see the
    // MFA/credential-cache note in ParameterKeyNormalizer).
    assertEquals(
        "clientStoreTemporaryCredential",
        ParameterKeyNormalizer.normalize("clientStoreTemporaryCredential"));
  }

  @ParameterizedTest
  @CsvSource({
    "CERT_REVOCATION_CHECK_MODE, crl_check_mode",
    "certRevocationCheckMode, crl_check_mode",
    "cert_revocation_check_mode, crl_check_mode",
    "ALLOW_CERTIFICATES_WITHOUT_CRL_URL, crl_allow_certificates_without_crl_url",
    "allowCertificatesWithoutCrlUrl, crl_allow_certificates_without_crl_url",
    "ENABLE_CRL_IN_MEMORY_CACHING, crl_enable_memory_caching",
    "enableCrlInMemoryCaching, crl_enable_memory_caching",
    "ENABLE_CRL_DISK_CACHING, crl_enable_disk_caching",
    "enableCrlDiskCaching, crl_enable_disk_caching",
    "CRL_CACHE_VALIDITY_TIME, crl_validity_time",
    "crlCacheValidityTime, crl_validity_time",
    "CRL_RESPONSE_CACHE_DIR, crl_cache_dir",
    "crlResponseCacheDir, crl_cache_dir",
  })
  void shouldMapLegacyCrlProperties(String legacy, String canonical) {
    assertEquals(canonical, ParameterKeyNormalizer.normalize(legacy));
  }

  @Test
  void shouldMapLegacyDataSourcePropertyKeys() {
    assertAll(
        () ->
            assertEquals(
                "preserve_underscores_in_hostname",
                ParameterKeyNormalizer.normalize("allowUnderscoresInHost")),
        () ->
            assertEquals("query_timeout", ParameterKeyNormalizer.normalize("queryTimeoutSeconds")),
        () -> assertEquals("query_timeout", ParameterKeyNormalizer.normalize("queryTimeout")),
        () ->
            assertEquals("retry_max_attempts", ParameterKeyNormalizer.normalize("maxHttpRetries")),
        () ->
            assertEquals(
                "put_get_max_attempts", ParameterKeyNormalizer.normalize("putGetMaxRetries")),
        () ->
            assertEquals(
                "upload_stream_max_buffer_bytes",
                ParameterKeyNormalizer.normalize("uploadStreamMaxBufferBytes")),
        () -> assertEquals("proxy_host", ParameterKeyNormalizer.normalize("proxyHost")),
        () -> assertEquals("proxy_port", ParameterKeyNormalizer.normalize("proxyPort")),
        () -> assertEquals("proxy_user", ParameterKeyNormalizer.normalize("proxyUser")),
        () -> assertEquals("proxy_password", ParameterKeyNormalizer.normalize("proxyPassword")),
        () -> assertEquals("no_proxy", ParameterKeyNormalizer.normalize("nonProxyHosts")),
        () ->
            assertEquals(
                "enable_connection_diag", ParameterKeyNormalizer.normalize("enableDiagnostics")),
        () ->
            assertEquals(
                "enable_connection_diag", ParameterKeyNormalizer.normalize("ENABLE_DIAGNOSTICS")),
        () ->
            assertEquals(
                "enable_connection_diag", ParameterKeyNormalizer.normalize("enable_diagnostics")),
        () ->
            assertEquals(
                "connection_diag_allowlist_path",
                ParameterKeyNormalizer.normalize("diagnosticsAllowlistFile")),
        () ->
            assertEquals(
                "connection_diag_allowlist_path",
                ParameterKeyNormalizer.normalize("DIAGNOSTICS_ALLOWLIST_FILE")),
        () ->
            assertEquals(
                "connection_diag_allowlist_path",
                ParameterKeyNormalizer.normalize("diagnostics_allowlist_file")),
        () ->
            assertEquals(
                "platform_detection_timeout_ms",
                ParameterKeyNormalizer.normalize("platformDetectionTimeoutMs")),
        () ->
            assertEquals(
                "disable_platform_detection",
                ParameterKeyNormalizer.normalize("disablePlatformDetection")));
  }
}
