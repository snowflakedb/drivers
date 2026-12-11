namespace Snowflake.Data.Client;

#if NETFRAMEWORK
public partial class SnowflakeDbException
{
    /// <summary>The ANSI SQL state of the failure, or <see langword="null"/> when it has none.</summary>
    public string? SqlState => _sqlState;
}
#else
public partial class SnowflakeDbException
{
    /// <summary>The ANSI SQL state of the failure, or <see langword="null"/> when it has none.</summary>
    /// <remarks>Overrides <see cref="System.Data.Common.DbException.SqlState"/>, so code that reads it through the base type sees the same value.</remarks>
    public override string? SqlState => _sqlState;

    /// <summary>Whether retrying the operation that failed may succeed without any other change.</summary>
    /// <remarks>
    /// True for a network failure or a timeout that sf_core reports. A failure the driver detects itself, a server
    /// error, an expired <c>CommandTimeout</c> and a cancellation are not transient.
    /// </remarks>
    public override bool IsTransient => Transient;
}
#endif
