package net.snowflake.client.internal.core.arrow.converters;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.Map;
import net.snowflake.client.internal.core.arrow.TestHelper;
import net.snowflake.client.internal.core.arrow.vector.Column;
import net.snowflake.client.internal.core.arrow.vector.ColumnBuilder;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

class IpAddressConverterTest extends BaseConverterTest {

  private static Column ipAddressVector(String... values) {
    Map<String, String> metadata = Collections.singletonMap("logicalType", "IPADDRESS");
    Column vector = ColumnBuilder.of("ip", Column.PhysicalKind.UTF8, metadata);
    for (int i = 0; i < values.length; i++) {
      if (values[i] == null) {
        ColumnBuilder.setNull(vector, i);
      } else {
        ColumnBuilder.set(vector, i, values[i].getBytes(StandardCharsets.UTF_8));
      }
    }
    ColumnBuilder.setValueCount(vector, values.length);
    return vector;
  }

  @Test
  void shouldDispatchIpAddressLogicalTypeToIpAddressConverter() {
    Column vector = ipAddressVector("10.0.0.1");
    assertInstanceOf(
        IpAddressConverter.class, ArrowVectorConverterUtil.initConverter(vector, this, 0));
    ColumnBuilder.clear(vector);
  }

  @Test
  void shouldConvertIpv4AndIpv6ToInetAddress() throws Exception {
    Column vector = ipAddressVector("192.168.0.1", null, "2001:db8::1");
    ArrowVectorConverter converter = new IpAddressConverter(vector, 0, this);

    Object ipv4 = converter.toObject(0);
    assertInstanceOf(Inet4Address.class, ipv4);
    assertEquals(InetAddress.getByName("192.168.0.1"), ipv4);
    assertEquals("192.168.0.1", ((InetAddress) ipv4).getHostName());
    assertEquals("192.168.0.1", converter.toString(0));

    assertTrue(converter.isNull(1));
    assertNull(converter.toObject(1));
    assertNull(converter.toString(1));

    Object ipv6 = converter.toObject(2);
    assertInstanceOf(Inet6Address.class, ipv6);
    assertEquals(InetAddress.getByName("2001:db8::1"), ipv6);
    assertEquals("2001:db8::1", ((InetAddress) ipv6).getHostName());
    assertEquals("2001:db8::1", converter.toString(2));

    ColumnBuilder.clear(vector);
  }

  @ParameterizedTest
  @ValueSource(strings = {"not-an-ip", "256.0.0.1", "10.0.0", "1.2.3.4.5", "2001:db8::zz", ""})
  void shouldRejectInvalidIpAddressText(String text) {
    Column vector = ipAddressVector(text);
    ArrowVectorConverter converter = new IpAddressConverter(vector, 0, this);

    TestHelper.assertSFException(invalidConversionErrorCode, () -> converter.toObject(0));

    ColumnBuilder.clear(vector);
  }
}
