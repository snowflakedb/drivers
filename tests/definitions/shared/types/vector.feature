@python @jdbc @odbc @nodejs @dotnet @core_not_needed
Feature: VECTOR type support
  # Snowflake VECTOR type stores fixed-size arrays of numeric values.
  # Subtypes: INT (integer) and FLOAT (32-bit floating-point).
  # Maximum dimension: 4096.
  # Reference: https://docs.snowflake.com/en/sql-reference/data-types-vector

  # =========================================================================== #
  #                               Type casting                                  #
  # =========================================================================== #

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should cast vector values to appropriate type
    # Python: INT vectors should be list[int], FLOAT vectors should be list[float]
    # JDBC: getString returns compact JSON-style strings; getArray returns Integer[] / Float[]
    # Node.js: both subtypes are a native number[] (JS has no int/float list split)
    Given Snowflake client is logged in
    When Query "SELECT [1, 2, 3]::VECTOR(INT, 3), [1.5, 2.5, 3.5]::VECTOR(FLOAT, 3)" is executed
    Then All values should be returned as appropriate type

  # =========================================================================== #
  #                     SELECT with literals (no tables)                        #
  # =========================================================================== #

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario Outline: should select <subtype> vector literal
    Given Snowflake client is logged in
    When Query "SELECT <expected_value>::VECTOR(<vec_type>, ...)" is executed
    Then Result should contain <subtype> vector <expected_value>

    Examples:
      | subtype   | vec_type | expected_value              |
      | INT-3d    | INT      | [1, 3, -5]                  |
      | INT-2d    | INT      | [40, 1234567]               |
      | FLOAT-5d  | FLOAT    | [1.8, -3.4, 6.7, 0.0, 2.3] |

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should handle NULL vector values from literals
    Given Snowflake client is logged in
    When Query "SELECT [1, 2, 3]::VECTOR(INT, 3), NULL::VECTOR(INT, 3), NULL::VECTOR(FLOAT, 3)" is executed
    Then Result should contain [[1, 2, 3], NULL, NULL]

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario Outline: should select <subtype> vector boundary values
    # VECTOR(INT) stores 32-bit signed integers: [-2147483648, 2147483647]
    # VECTOR(FLOAT) stores IEEE 754 binary32. The maximum finite value is
    # (2^24 - 1) * 2^104. The 8-digit form 3.4028235e38 is larger than that,
    # and Snowflake rejects that cast as overflow today.
    Given Snowflake client is logged in
    When Query "SELECT <expected_value>::VECTOR(<vec_type>, ...)" is executed
    Then Result should preserve <subtype> boundary values

    Examples:
      | subtype | vec_type | expected_value                                                                                 |
      | INT     | INT      | [-2147483648, 2147483647, 0]                                                                   |
      | FLOAT   | FLOAT    | [3.4028234663852885981170418348451692544e38, -3.4028234663852885981170418348451692544e38, 0.0] |

  @python_e2e @jdbc_e2e @odbc_e2e @dotnet_e2e
  Scenario: should preserve FLOAT smallest-normal
    # VECTOR(FLOAT) must round-trip the smallest IEEE 754 single-precision
    # normal value (1.1754944e-38) without underflowing to zero.
    Given Snowflake client is logged in
    When Query selects a VECTOR(FLOAT, ...) containing FLOAT32_SMALLEST_NORMAL
    Then the smallest-normal value must not underflow to zero

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should select max-dimension vector
    Given Snowflake client is logged in
    When Query selecting 4096-element float vector is executed
    Then Result should be a valid 4096-element float vector

  # =========================================================================== #
  #                           Table operations                                  #
  # =========================================================================== #

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should select vector values from table
    Given Snowflake client is logged in
    And Table with VECTOR(INT, 3) and VECTOR(FLOAT, 5) columns exists with values
    When Query "SELECT * FROM <table> ORDER BY id" is executed
    Then Result should contain the expected integer and float vector values

  @python_e2e @jdbc_e2e @odbc_e2e @nodejs_e2e @dotnet_e2e
  Scenario: should handle NULL vector values from table
    Given Snowflake client is logged in
    And Table with VECTOR columns exist containing NULLs and values
    When Query "SELECT * FROM <table> ORDER BY id" is executed
    Then Result should contain both vector values and NULLs

  # =========================================================================== #
  #                       Multiple chunks downloading                           #
  # =========================================================================== #

  @python_e2e @jdbc_e2e @odbc_e2e @dotnet_e2e
  Scenario: should download vector data in multiple chunks
    Given Snowflake client is logged in
    When Query generating 20000 integer vectors is executed
    Then All 20000 rows should be fetched with valid 3-element integer vectors
