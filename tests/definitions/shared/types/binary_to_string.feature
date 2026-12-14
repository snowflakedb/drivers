@nodejs @core_not_needed @odbc @dotnet
Feature: String representation of binary data
  # BINARY_OUTPUT_FORMAT controls how binary data is encoded when converted to STRING.
  # This affects explicit string conversion methods (e.g., fetchAsString in Node.js)
  # if supported by the driver.
  # Formats:
  #   - HEX (Default): Each byte encoded as 2 uppercase hex characters (e.g., 0x01 → "01")
  #   - BASE64: Standard Base64 encoding with padding (e.g., 0x01 0x23 0x45 → "ASNF")

  @nodejs_e2e @odbc_e2e @dotnet_e2e
  Scenario: should encode binary as HEX string by default
    # HEX is the default BINARY_OUTPUT_FORMAT: each byte becomes 2 uppercase hexadecimal characters
    # Example: bytes 0x01 0x23 0x45 0x67 0x89 0xAB 0xCD 0xEF → "0123456789ABCDEF"
    Given Snowflake client is logged in
    When Query "SELECT X'0123456789ABCDEF' AS bin" is executed
    And bin is converted to string representation
    Then the string should be '0123456789ABCDEF'

  # ODBC converts BINARY to SQL_C_CHAR as uppercase HEX only. There is no
  # statement-level BINARY_OUTPUT_FORMAT, matching the 3.x driver.
  # .NET reads BINARY as text without consulting BINARY_OUTPUT_FORMAT, as the
  # previous .NET driver does.
  @nodejs_e2e @odbc_not_needed @dotnet_not_needed
  Scenario: should encode binary as BASE64 string when BINARY_OUTPUT_FORMAT is set to BASE64 for the query
    # BASE64 encoding: standard Base64 with padding
    # Example: bytes 0x01 0x23 0x45 0x67 0x89 0xAB 0xCD 0xEF → "ASNFZ4mrze8="
    Given Snowflake client is logged in
    When Query "SELECT X'0123456789ABCDEF' AS bin" is executed with statement-level BINARY_OUTPUT_FORMAT 'BASE64'
    And bin is converted to string representation
    Then the string should be 'ASNFZ4mrze8='
