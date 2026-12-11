package net.snowflake.jdbc.e2e.types;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.junit.jupiter.api.Assumptions.assumeTrue;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.nio.ByteBuffer;
import java.sql.Connection;
import java.sql.ResultSetMetaData;
import java.sql.Types;
import net.snowflake.client.api.resultset.SnowflakeResultSet;
import net.snowflake.jdbc.utils.SnowflakeIntegrationTestBase;
import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

/**
 * IPADDRESS values come back as {@link InetAddress} when the server returns native IPADDRESS result
 * metadata. Servers that return IPADDRESS columns as TEXT skip this class.
 */
public class IpaddressTests extends SnowflakeIntegrationTestBase {
  private static final int LARGE_RESULT_SET_SIZE = 100_000;
  private static final long SPLIT_PER_CHUNK = 1L;

  @BeforeAll
  void requireNativeIpAddress() throws Exception {
    withQueryResult(
        getDefaultConnection(),
        "SELECT '10.0.0.1'::IPADDRESS",
        resultSet ->
            assumeTrue(
                "IPADDRESS".equals(resultSet.getMetaData().getColumnTypeName(1)),
                "server returns IPADDRESS columns as TEXT"));
  }

  @Test
  public void shouldReturnIpAddressObjects() throws Exception {
    // Given Snowflake client is logged in
    Connection connection = getDefaultConnection();

    // When Query "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS" is
    // executed
    withQueryResult(
        connection,
        "SELECT '192.168.0.1'::IPADDRESS, '2001:db8::1'::IPADDRESS, NULL::IPADDRESS",
        resultSet -> {
          assertTrue(resultSet.next());

          // Then Result should contain IPv4 address 192.168.0.1, IPv6 address 2001:db8::1 and NULL
          Object ipv4 = resultSet.getObject(1);
          assertInstanceOf(Inet4Address.class, ipv4);
          assertEquals(InetAddress.getByName("192.168.0.1"), ipv4);
          assertEquals(ipv4, resultSet.getObject(1, InetAddress.class));
          Object ipv6 = resultSet.getObject(2);
          assertInstanceOf(Inet6Address.class, ipv6);
          assertEquals(InetAddress.getByName("2001:db8::1"), ipv6);
          assertEquals(ipv6, resultSet.getObject(2, InetAddress.class));
          assertNull(resultSet.getObject(3));
          assertTrue(resultSet.wasNull());
          assertEquals("192.168.0.1", resultSet.getString(1));
          assertEquals("2001:db8::1", resultSet.getString(2));
          assertFalse(resultSet.next());
        });
  }

  @Test
  public void shouldReturnUncompressedIpv6LiteralAsAnEqualAddress() throws Exception {
    // Given Snowflake client is logged in
    Connection connection = getDefaultConnection();

    // When Query "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS" is executed
    withQueryResult(
        connection,
        "SELECT '2001:0DB8:0000:0000:0000:0000:0000:0001'::IPADDRESS",
        resultSet -> {
          assertTrue(resultSet.next());

          // Then Result should contain an IPv6 address equal to 2001:db8::1
          Object value = resultSet.getObject(1);
          assertInstanceOf(Inet6Address.class, value);
          assertEquals(InetAddress.getByName("2001:db8::1"), value);
          assertFalse(resultSet.next());
        });
  }

  @Test
  public void shouldDescribeIpaddressColumns() throws Exception {
    // Given Snowflake client is logged in
    Connection connection = getDefaultConnection();

    // When Query "SELECT '10.0.0.1'::IPADDRESS AS ip" is executed
    withQueryResult(
        connection,
        "SELECT '10.0.0.1'::IPADDRESS AS ip",
        resultSet -> {

          // Then Column metadata should report the IPADDRESS type
          ResultSetMetaData meta = resultSet.getMetaData();
          assertEquals("IP", meta.getColumnName(1));
          assertEquals(Types.OTHER, meta.getColumnType(1));
          assertEquals("IPADDRESS", meta.getColumnTypeName(1));
          assertEquals(InetAddress.class.getName(), meta.getColumnClassName(1));
        });
  }

  @Test
  public void shouldDownloadLargeResultSetWithMultipleChunksForIpaddress() throws Exception {
    // Given Snowflake client is logged in
    Connection connection = getDefaultConnection();

    // When Query selecting 100000 sequential IPv4 addresses starting at 10.0.0.0 ordered by
    // sequence is executed
    withQueryResult(
        connection,
        "SELECT (10 || '.' || FLOOR(n / 65536) || '.' || (FLOOR(n / 256) % 256) || '.' || (n % 256))"
            + "::IPADDRESS FROM (SELECT ROW_NUMBER() OVER (ORDER BY seq8()) - 1 AS n"
            + " FROM TABLE(GENERATOR(ROWCOUNT => "
            + LARGE_RESULT_SET_SIZE
            + "))) ORDER BY n",
        resultSet -> {

          // Then Result should span more than one result chunk
          assertTrue(
              resultSet
                      .unwrap(SnowflakeResultSet.class)
                      .getResultSetSerializables(SPLIT_PER_CHUNK)
                      .size()
                  > 1);

          // And Result should contain the 100000 sequential IPv4 addresses in order
          int firstAddress =
              ByteBuffer.wrap(InetAddress.getByName("10.0.0.0").getAddress()).getInt();
          int rows = 0;
          while (resultSet.next()) {
            byte[] expected = ByteBuffer.allocate(4).putInt(firstAddress + rows).array();
            assertEquals(InetAddress.getByAddress(expected), resultSet.getObject(1), "row " + rows);
            rows++;
          }
          assertEquals(LARGE_RESULT_SET_SIZE, rows);
        });
  }

  @ParameterizedTest
  @ValueSource(strings = {"172.16.0.1", "fe80::1"})
  public void shouldRoundTripBoundIpAddress(String literal) throws Exception {
    // Given Snowflake client is logged in
    Connection connection = getDefaultConnection();
    InetAddress value = InetAddress.getByName(literal);

    // When Query "SELECT ?::IPADDRESS" is executed with a bound IPv4 or IPv6 address
    withPreparedQueryResult(
        connection,
        "SELECT ?::IPADDRESS",
        statement -> statement.setObject(1, value),
        resultSet -> {
          assertTrue(resultSet.next());

          // Then Result should contain the bound address
          assertEquals(value, resultSet.getObject(1));
        });
  }
}
