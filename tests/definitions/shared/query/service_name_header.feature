@core
Feature: X-Snowflake-Service request header

  Login and query responses can set the SERVICE_NAME session parameter. The
  driver sends its current value in the X-Snowflake-Service header of every
  request after login, so the requests reach the same cluster.

  @core_int
  Scenario: should send service name header when login returns service name
    Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    When the client executes a query
    Then the query request carries X-Snowflake-Service "my-cluster"

  @core_int
  Scenario: should pick up service name changed by prior query response
    Given a wiremock server whose login response sets SERVICE_NAME to "cluster-a"
    And the first query response changes SERVICE_NAME to "cluster-b"
    When the client executes two queries
    Then the first query request carries X-Snowflake-Service "cluster-a"
    And the second query request carries X-Snowflake-Service "cluster-b"

  @core_int
  Scenario: should stop sending service name header after a query response clears it
    Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    And the first query response clears SERVICE_NAME
    When the client executes two queries
    Then the first query request carries X-Snowflake-Service "my-cluster"
    And the second query request has no X-Snowflake-Service header

  @core_int
  Scenario: should pick up service name changed by a polled query result
    Given a wiremock server whose login response sets SERVICE_NAME to "cluster-a"
    And the first query result poll changes SERVICE_NAME to "cluster-b"
    When the client executes two queries
    Then the result poll carries X-Snowflake-Service "cluster-a"
    And the second query request carries X-Snowflake-Service "cluster-b"

  @core_int
  Scenario: should send service name header on every request after login
    Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    And the first result poll reports an expired session
    When the client executes a query and closes the connection
    Then the client sends query, result poll, token renewal and logout requests
    And every request after login carries X-Snowflake-Service "my-cluster"

  @core_int
  Scenario: should send service name header on async execution requests
    Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    When the client submits a query asynchronously, gets its status and aborts it
    Then the client sends async query, query status and abort requests
    And every request after login carries X-Snowflake-Service "my-cluster"

  @core_int
  Scenario: should send service name header on the abort request after a query timeout
    Given a wiremock server whose login response sets SERVICE_NAME to "my-cluster"
    And the query response arrives after the client-side query timeout
    When the client executes a query
    Then the client sends an abort request for the timed-out query
    And the abort request carries X-Snowflake-Service "my-cluster"
