@core @python @odbc @dotnet
Feature: Session Logout

  # Core-level HTTP protocol details are in core/session/logout.feature
  # Auto-detection scenarios moved to fire-and-forget ticket (SNOW-2923705)
  # Resource cleanup (heartbeat/telemetry/QCC) scenarios delegated to respective tickets

  # ===========================================================================
  #                          Token Cleanup
  # ===========================================================================

  # ODBC does not expose session or master tokens on the connection handle.
  # SQLDisconnect invalidates the DBC; applications cannot observe Connection.tokens.
  # .NET: neither .NET driver exposes session or master tokens on the connection.
  @core_e2e @python_e2e @odbc_not_needed @dotnet_not_needed
  Scenario Outline: should cleanup all tokens on close regardless of whether logout was sent
    # Tests that tokens are cleared regardless of logout decision
    Given Snowflake client is logged in
    And server_session_keep_alive is set to <server_session_keep_alive>
    When Connection is closed
    Then Session token in Connection.tokens is null
    And Master token in Connection.tokens is null

    Examples:
      | server_session_keep_alive |
      | False                     |
      | True                      |
      | None                      |

  @core_e2e @python_e2e @odbc_e2e @dotnet_e2e
  Scenario: should be idempotent when close called multiple times
    Given Snowflake client is logged in
    When Connection is closed
    And Connection is closed again
    And Connection is closed a third time
    Then Only one logout request is sent
    And No errors are thrown

  # ===========================================================================
  #                    Post-Logout Session Invalidation
  # ===========================================================================

  @core_e2e @python_e2e @odbc_e2e @dotnet_e2e
  Scenario: should reject queries client-side after connection is closed
    Given Snowflake client is logged in
    And Simple query SELECT 1 executes successfully
    When Connection is closed
    And Query is attempted on closed connection
    Then the query fails with a connection-closed error

  # ===========================================================================
  #                        Process Exit and Thread Management
  # ===========================================================================

  # @core_e2e — deferred: requires SNOW-2881763 (Heartbeat) and SNOW-2912513 (Telemetry)
  Scenario: should allow process to exit cleanly when session kept alive
    # Requires: SNOW-2881763 (Heartbeat), SNOW-2912513 (Telemetry)
    Given Connection with heartbeat enabled
    And Telemetry cache is active
    And server_session_keep_alive is set to true
    When Connection is closed
    Then Heartbeat is stopped
    And Telemetry cache is flushed
    And Process can exit immediately without hanging


  # ===========================================================================
  #                        Concurrency
  # ===========================================================================

  @core_e2e @python_e2e @odbc_e2e
  Scenario: should handle concurrent close calls safely
    Given Snowflake client is logged in
    When Connection is closed from multiple threads concurrently
    Then Only one logout request is sent
    And All close calls return successfully

  # ===========================================================================
  #                        Best-Effort Error Handling
  # ===========================================================================

  @odbc_e2e
  Scenario: should succeed even when server returns error during logout
    Given Snowflake client is logged in
    And Server will return 500 on logout
    When Connection is closed
    Then Disconnect succeeds
    And Logout was attempted
