using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Client;

/// <summary>The driver does not support the requested operation or type.</summary>
/// <remarks>
/// Thrown for an ADO.NET feature the driver does not offer, such as a <see cref="System.Data.CommandType"/> other
/// than <see cref="System.Data.CommandType.Text"/> or a parameter of another provider; a parameter type that cannot
/// be bound; and an operation sf_core reports as not implemented. Members the driver has not implemented yet throw
/// <see cref="NotImplementedException"/> instead.
/// </remarks>
public sealed class SnowflakeNotSupportedException : SnowflakeDbException
{
    internal SnowflakeNotSupportedException(SnowflakeDbExceptionParts parts)
        : base(parts)
    {
    }
}
