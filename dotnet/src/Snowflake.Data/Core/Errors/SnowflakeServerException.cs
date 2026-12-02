namespace Snowflake.Data.Core.Errors;

/// <summary>A failure reported with a Snowflake vendor code, as the server reports query errors.</summary>
internal sealed class SnowflakeServerException : SnowflakeException
{
    internal SnowflakeServerException(string? sqlState, int vendorCode, string message, string? queryId, Exception? innerException = null)
        : this(sqlState, vendorCode, message, queryId, new ErrorTraits(ErrorCategory.Query), innerException)
    {
    }

    internal SnowflakeServerException(string? sqlState, int vendorCode, string message, string? queryId, ErrorTraits traits, Exception? innerException = null)
        : base(message, queryId, innerException, traits)
    {
        SqlState = sqlState;
        VendorCode = vendorCode;
    }

    /// <summary>The ANSI SQL state the server reported, when it reported one.</summary>
    internal override string? SqlState { get; }

    /// <summary>The Snowflake vendor code the server reported.</summary>
    internal override int VendorCode { get; }

    internal override string PublicMessage => Message;
}
