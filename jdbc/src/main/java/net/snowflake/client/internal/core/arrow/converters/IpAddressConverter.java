package net.snowflake.client.internal.core.arrow.converters;

import java.net.InetAddress;
import java.net.UnknownHostException;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.api.resultset.SnowflakeType;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.core.arrow.vector.Column;

/**
 * Converts IPADDRESS columns, whose values are canonical IPv4/IPv6 text. {@link #toString} returns
 * that text; {@link #toObject} returns an {@link java.net.Inet4Address} or {@link
 * java.net.Inet6Address} parsed from the literal without any DNS lookup.
 */
public class IpAddressConverter extends VarCharConverter {
  static final String INET_ADDRESS_STR = "InetAddress";

  public IpAddressConverter(Column valueVector, int columnIndex, DataConversionContext context) {
    super(SnowflakeType.IPADDRESS.name(), valueVector, columnIndex, context);
  }

  @Override
  public Object toObject(int index) {
    String text = toString(index);
    return text == null ? null : parseLiteral(text);
  }

  private InetAddress parseLiteral(String text) {
    try {
      byte[] bytes;
      if (text.indexOf(':') >= 0) {
        // A bracketed host is parsed strictly as an IPv6 literal and never resolved through DNS.
        bytes = InetAddress.getByName("[" + text + "]").getAddress();
      } else {
        bytes = parseIpv4(text);
      }
      if (bytes != null) {
        // Keep the literal as the hostname so getHostName() does not reverse-resolve.
        return InetAddress.getByAddress(text, bytes);
      }
    } catch (UnknownHostException e) {
      // Falls through to the conversion error below.
    }
    throw SFSQLException.fromErrorCode(
        ErrorCode.INVALID_VALUE_CONVERT, logicalTypeStr, INET_ADDRESS_STR, text);
  }

  private static byte[] parseIpv4(String text) {
    String[] octets = text.split("\\.", -1);
    if (octets.length != 4) {
      return null;
    }
    byte[] bytes = new byte[4];
    for (int i = 0; i < 4; i++) {
      String octet = octets[i];
      if (octet.isEmpty() || octet.length() > 3) {
        return null;
      }
      int value = 0;
      for (int j = 0; j < octet.length(); j++) {
        char c = octet.charAt(j);
        if (c < '0' || c > '9') {
          return null;
        }
        value = value * 10 + (c - '0');
      }
      if (value > 255) {
        return null;
      }
      bytes[i] = (byte) value;
    }
    return bytes;
  }
}
