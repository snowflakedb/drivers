using Snowflake.Data.Proto;

namespace Snowflake.Data.Interfaces;

internal interface IConnectionHandleWrapper
{
    ConnectionHandle? ConnHandle { get; }

    /// <summary>
    /// Whether TIMESTAMP_LTZ values are read in the session's TIMEZONE instead of the machine's local time zone.
    /// </summary>
    bool HonorSessionTimezone { get; }

    /// <summary>The <c>ALLOW_NUMBER_OVERFLOW_AS_STRING</c> setting of the connection string the connection last opened with.</summary>
    bool NumberOverflowAsString { get; }
}
