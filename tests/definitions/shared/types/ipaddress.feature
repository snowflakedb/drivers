@python @jdbc @core_not_needed
Feature: IPADDRESS type support

  # Sessions set IPADDRESS_RESULT_COLUMN_TYPE = 2, so the server returns native IPADDRESS result metadata.

  # =========================================================================== #
  #                     SELECT with literals (no tables)                        #
  # =========================================================================== #

  @python_e2e @jdbc_e2e
  Scenario: should return ip address objects
    # Python: Values are returned as 'ipaddress.IPv4Address' / 'ipaddress.IPv6Address'
    # JDBC: Values are returned as 'java.net.Inet4Address' / 'java.net.Inet6Address'
    Given Snowflake client is logged in
    When Query "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS" is executed
    Then Result should contain IPv4 address 192.168.0.1, IPv6 address 2001:db8::1 and NULL

  @python_e2e
  Scenario: should return boundary ip addresses
    Given Snowflake client is logged in
    When Query selecting the lowest and highest IPv4 and IPv6 addresses is executed
    Then Result should contain 0.0.0.0, 255.255.255.255, :: and ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff

  @python_e2e @jdbc_e2e
  Scenario: should return uncompressed ipv6 literal as an equal address
    Given Snowflake client is logged in
    When Query "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS" is executed
    Then Result should contain an IPv6 address equal to 2001:db8::1

  @python_e2e @jdbc_e2e
  Scenario: should describe ipaddress columns
    Given Snowflake client is logged in
    When Query "SELECT '10.0.0.1'::IPADDRESS AS ip" is executed
    Then Column metadata should report the IPADDRESS type

  @python_e2e @jdbc_e2e
  Scenario: should download large result set with multiple chunks for ipaddress
    Given Snowflake client is logged in
    When Query selecting 100000 sequential IPv4 addresses starting at 10.0.0.0 ordered by sequence is executed
    Then Result should span more than one result chunk
    And Result should contain the 100000 sequential IPv4 addresses in order

  # =========================================================================== #
  #                             Table operations                                #
  # =========================================================================== #

  @python_e2e
  Scenario: should select ip addresses from table
    Given Snowflake client is logged in
    And Table with IPADDRESS rows [(1, 192.168.0.1), (2, 2001:db8::1), (3, NULL)] exists
    When Query "SELECT ip FROM <table> ORDER BY id" is executed
    Then Result should contain [192.168.0.1, 2001:db8::1, NULL] as IP addresses

  # =========================================================================== #
  #                            Parameter binding                                #
  # =========================================================================== #

  @python_e2e @jdbc_e2e
  Scenario: should round trip bound ip address
    Given Snowflake client is logged in
    When Query "SELECT ?::IPADDRESS" is executed with a bound IPv4 or IPv6 address
    Then Result should contain the bound address

  @python_e2e
  Scenario: should insert ip addresses using batch binding
    Given Snowflake client is logged in
    And Table with an INT id column and an IPADDRESS column exists
    When Rows [(1, 172.16.0.1), (2, fe80::1), (3, NULL)] are inserted with executemany using qmark binding
    Then Query "SELECT id, ip FROM <table> ORDER BY id" should return the inserted rows

  @python_e2e
  Scenario: should round trip ip address bound with client side binding
    # Python: pyformat binding interpolates the address text into the SQL on the client
    Given Snowflake client is logged in
    When Query "SELECT %s::IPADDRESS" is executed with a bound IPv4 or IPv6 address using pyformat binding
    Then Result should contain the bound address
