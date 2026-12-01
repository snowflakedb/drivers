# Python get_query_status(query_id) is not an ODBC API. ODBC observes statement
# execution through SQLExecDirect / SQLFetch return codes, not Snowflake query
# status by ID.
@python @nodejs @dotnet @odbc_not_needed
Feature: Query status

  @python_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should return success status for completed query
    Given Snowflake client is logged in
    When Query "SELECT 1" is executed
    And Query status is retrieved by query ID
    Then the query status should indicate success
    And the query should not be indicated as still running
    And the query should not be indicated as an error

  # get_query_status_info is the Python metadata API; Node.js uses a different shape.
  # .NET: GetQueryStatus returns only the QueryStatus enum; neither .NET driver exposes a metadata object.
  @python_e2e @dotnet_not_needed
  Scenario: should return metadata for completed query
    Given Snowflake client is logged in
    When Query "SELECT 1" is executed
    And Query status info is retrieved by query ID
    Then the query status info should indicate success
    And the query status info should include the query ID
    And the query status info should include a non-negative total duration
    And the query should not be indicated as still running
    And the query should not be indicated as an error

  @python_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should return error status for failed query
    Given Snowflake client is logged in
    When An invalid query is executed and the query ID is captured
    And Query status is retrieved by query ID
    Then the query status should indicate an error
    And the query should not be indicated as still running

  @python_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should indicate still running for in-progress query
    Given Snowflake client is logged in
    When A long-running query is submitted asynchronously
    And Query status is retrieved immediately
    Then the query status should indicate still running
    And the query should not be indicated as an error

  @python_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should return no data status for a non-existent query ID
    Given Snowflake client is logged in
    When Query status is retrieved for a non-existent query ID
    Then the query status should indicate no data
