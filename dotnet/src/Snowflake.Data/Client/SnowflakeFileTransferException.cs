using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>A PUT or GET transfer failed.</summary>
/// <remarks>
/// Covers a local or remote file that does not exist, an unsupported compression type, a failed upload or download,
/// and a local disk that is full.
/// </remarks>
public sealed class SnowflakeFileTransferException : SnowflakeDbException
{
    internal SnowflakeFileTransferException(SnowflakeDbExceptionParts parts)
        : base(parts)
    {
    }
}
