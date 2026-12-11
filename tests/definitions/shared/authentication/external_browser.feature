@core @python @odbc @jdbc @nodejs @dotnet
Feature: External Browser Authentication

  External browser SSO: user configures authenticator as EXTERNALBROWSER
  and UD opens the default browser for IdP login, then captures the token
  via a localhost callback to obtain a Snowflake session.

  # =============================================================================
  # E2E Tests - Real External Browser Authentication (headless browser container)
  # =============================================================================

  @python_e2e @odbc_e2e @jdbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should authenticate with external browser via Okta IdP
    Given External browser authentication is configured with valid Okta user
    When Trying to Connect with headless browser providing valid credentials
    Then Login is successful and simple query can be executed

  @python_e2e @odbc_e2e @jdbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should reuse cached ID token without browser interaction
    Given External browser authentication is configured with caching enabled and a token has been cached from a previous connection
    When Trying to Connect without browser interaction
    Then Login is successful and simple query can be executed

  # =============================================================================
  # Integration Tests - Mocked External Browser Authentication
  # =============================================================================

  @core_int @python_int @odbc_int @jdbc_int @nodejs_int
  Scenario: should login with external browser using simulated callback
    Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    And Login endpoint returns success
    When Trying to Connect with simulated browser callback delivering a token
    Then Login is successful
    And Login request contains EXTERNALBROWSER authenticator, token, proof key, and login name

  # The injected opener is an sf_core-level seam: a wrapper-supplied
  # callback replaces the system-browser launch. Only core exercises it.
  @core_int
  Scenario: should login with external browser through injected opener
    Given Wiremock returns an ssoUrl carrying the loopback redirect port and login endpoint returns success
    And A browser opener callback is injected on the connection
    When Trying to Connect
    Then The injected opener receives the SSO URL and login is successful

  @core_int @python_int @odbc_int @jdbc_int @nodejs_int @dotnet_e2e
  Scenario: should fail when authenticator-request returns forbidden
    Given Wiremock returns HTTP 403 for authenticator-request
    When Trying to Connect
    Then Connection fails with authenticator error

  @core_int @python_int @odbc_int @jdbc_int @nodejs_int @dotnet_e2e
  Scenario: should fail when authenticator-request returns logical failure
    Given Wiremock returns success false for authenticator-request
    When Trying to Connect
    Then Connection fails with authenticator error

  @core_int @nodejs_int @dotnet_e2e
  Scenario: should fail when authenticator-request reports SSO URL generation failure
    Given Wiremock returns SSO URL generation failure for authenticator-request
    When Trying to Connect
    Then Connection fails with error 390511

  @core_int @python_int @odbc_int @jdbc_int @nodejs_int
  Scenario: should fail with timeout when no browser callback arrives
    Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    And Authentication timeout is set to 2 seconds
    When Trying to Connect without any browser callback
    Then Connection fails with timeout or browser error

  @core_int @python_int @odbc_int @jdbc_int @nodejs_int
  Scenario: should fail when login request is rejected after browser callback
    Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    And Login endpoint returns failure
    When Trying to Connect with simulated browser callback delivering a token
    Then Connection fails with login error

  # =============================================================================
  # Integration Tests - SSO URL validation (SNOW-3649282)
  # =============================================================================

  @core_int
  Scenario: should validate browser url
    Given Wiremock returns an ssoUrl containing a shell metacharacter
    When Trying to Connect
    Then Connection fails before the browser is opened

  @core_int
  Scenario: should login when sso url has multi param query string
    Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    And Login endpoint returns success
    When Trying to Connect with simulated browser callback delivering a token
    Then Login is successful

  # =============================================================================
  # Integration Tests - Callback Origin matching (SNOW-3663593)
  # =============================================================================

  @core_int
  Scenario: should ignore a foreign origin callback then accept the legitimate one
    Given Wiremock returns valid ssoUrl and proofKey for authenticator-request
    And Login endpoint returns success
    When Trying to Connect after a foreign-origin token and then a legitimate callback
    Then Login is successful
    And Login request contains EXTERNALBROWSER authenticator, token, proof key, and login name
