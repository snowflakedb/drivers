using Snowflake.Data.Client;

namespace Snowflake.Data.Core.Errors;

/// <summary>The values a <see cref="SnowflakeDbException"/> is built from.</summary>
/// <param name="SqlState">The ANSI SQL state of the failure, when known.</param>
/// <param name="VendorCode">The Snowflake vendor code of the failure.</param>
/// <param name="ErrorMessage">The description of the failure, without the SQL state, vendor code and query ID.</param>
/// <param name="QueryId">The Snowflake query ID the failure belongs to, when known.</param>
/// <param name="InnerException">The cause of the failure, when there is one.</param>
/// <param name="IsTransient">Whether retrying the operation may succeed without any other change.</param>
internal readonly record struct SnowflakeDbExceptionParts(
    string? SqlState,
    int VendorCode,
    string ErrorMessage,
    string? QueryId,
    Exception? InnerException,
    bool IsTransient = false);
