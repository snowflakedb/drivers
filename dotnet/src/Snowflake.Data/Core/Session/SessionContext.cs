using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>
/// The database, schema, warehouse, and role that sf_core reports for a session. A value is null when sf_core has none.
/// </summary>
/// <remarks>
/// Two contexts are equal when these four values are equal, so a comparison detects only <c>USE DATABASE</c>,
/// <c>USE SCHEMA</c>, <c>USE WAREHOUSE</c>, and <c>USE ROLE</c>. It does not detect <c>USE SECONDARY ROLES</c>,
/// <c>ALTER SESSION SET</c> parameters such as <c>QUERY_TAG</c> or <c>TIMEZONE</c>, session variables set with
/// <c>SET</c>, or temporary objects. The old driver tracks the same four values and has the same gap.
/// </remarks>
internal sealed record SessionContext(string? Database, string? Schema, string? Warehouse, string? Role)
{
    /// <summary>Reads the context from a <c>ConnectionGetInfo</c> response.</summary>
    internal static SessionContext From(ConnectionGetInfoResponse info) =>
        new(
            info.HasDatabase ? info.Database : null,
            info.HasSchema ? info.Schema : null,
            info.HasWarehouse ? info.Warehouse : null,
            info.HasRole ? info.Role : null);
}
