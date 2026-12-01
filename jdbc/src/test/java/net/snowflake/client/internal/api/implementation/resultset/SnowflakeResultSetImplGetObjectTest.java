package net.snowflake.client.internal.api.implementation.resultset;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

import java.net.InetAddress;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;
import net.snowflake.client.internal.api.implementation.resultset.metadata.SnowflakeResultSetMetaDataImpl;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;

class SnowflakeResultSetImplGetObjectTest {

  private static final String QUERY_ID = "01ab-cdef-0000-0000";

  private RowReader mockRowReader;
  private SnowflakeResultSetMetaDataImpl mockMetaData;
  private SnowflakeResultSetImpl resultSet;

  @BeforeEach
  void setUp() {
    mockRowReader = mock(RowReader.class);
    mockMetaData = mock(SnowflakeResultSetMetaDataImpl.class);
    resultSet = new SnowflakeResultSetImpl(null, QUERY_ID, mockRowReader, mockMetaData, false);
  }

  @Test
  void shouldReturnNullForNullInetAddressColumn() {
    when(mockRowReader.getObject(1)).thenReturn(null);

    assertNull(resultSet.getObject(1, InetAddress.class));
  }

  @Test
  void shouldReturnInetAddressWhenColumnValueIsInetAddress() throws Exception {
    InetAddress address = InetAddress.getByName("10.0.0.1");
    when(mockRowReader.getObject(1)).thenReturn(address);

    assertEquals(address, resultSet.getObject(1, InetAddress.class));
  }

  @Test
  void shouldRejectInvalidConversionWhenColumnIsNotInetAddress() {
    when(mockRowReader.getObject(1)).thenReturn("not-an-address");
    when(mockMetaData.getColumnTypeName(1)).thenReturn("VARCHAR");

    SFSQLException thrown =
        assertThrows(SFSQLException.class, () -> resultSet.getObject(1, InetAddress.class));

    assertEquals(ErrorCode.INVALID_VALUE_CONVERT, thrown.getErrorCode());
  }
}
