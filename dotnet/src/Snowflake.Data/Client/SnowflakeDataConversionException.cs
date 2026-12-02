using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>A value could not be converted between its Snowflake type and the requested .NET type.</summary>
/// <remarks>
/// Thrown by the typed getters of <see cref="SnowflakeDbDataReader"/>, for example for a SQL NULL read as a value
/// type, and when a structured type cannot be read.
/// </remarks>
public sealed class SnowflakeDataConversionException : SnowflakeDbException
{
    internal SnowflakeDataConversionException(SnowflakeDbExceptionParts parts)
        : base(parts)
    {
    }
}
