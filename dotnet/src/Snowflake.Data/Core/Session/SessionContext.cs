using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>
/// The database, schema, warehouse, and role that sf_core reports for a session. A value is null when sf_core has none.
/// </summary>
/// <remarks>
/// <see cref="HasChangedFrom"/> detects only <c>USE DATABASE</c>, <c>USE SCHEMA</c>, <c>USE WAREHOUSE</c>, and
/// <c>USE ROLE</c>. It does not detect <c>USE SECONDARY ROLES</c>, <c>ALTER SESSION SET</c> parameters such as
/// <c>QUERY_TAG</c> or <c>TIMEZONE</c>, session variables set with <c>SET</c>, or temporary objects. The old driver
/// tracks the same four values and has the same gap.
/// </remarks>
internal sealed record SessionContext(string? Database, string? Schema, string? Warehouse, string? Role)
{
    private const string EscapedQuote = "\\\"";
    private const string Quote = "\"";

    /// <summary>Reads the context from a <c>ConnectionGetInfo</c> response.</summary>
    internal static SessionContext From(ConnectionGetInfoResponse info) =>
        new(
            info.HasDatabase ? info.Database : null,
            info.HasSchema ? info.Schema : null,
            info.HasWarehouse ? info.Warehouse : null,
            info.HasRole ? info.Role : null);

    /// <summary>
    /// Whether any of the four values differs from <paramref name="initial"/> under the old driver's rules for a pooled
    /// session.
    /// </summary>
    /// <remarks>
    /// A value counts as changed only when both values are non-empty. A value is compared case-insensitively unless it
    /// is quoted: the current value is wrapped in escaped quotes (<c>\"</c>, at least four characters), or the initial
    /// value starts with a quote. The escaped quotes of the current value are unescaped before the comparison. The old
    /// driver applies these rules after every query and keeps a change once it sees one; this compares two snapshots,
    /// so a value that was switched and switched back, or first set and then switched, is not a change here.
    /// </remarks>
    internal bool HasChangedFrom(SessionContext initial) =>
        ValueChanged(initial.Database, Database)
        || ValueChanged(initial.Schema, Schema)
        || ValueChanged(initial.Warehouse, Warehouse)
        || ValueChanged(initial.Role, Role);

    private static bool ValueChanged(string? initial, string? current)
    {
        if (string.IsNullOrEmpty(current) || string.IsNullOrEmpty(initial))
            return false;

        var quoted = current!.Length >= 4
            && current.StartsWith(EscapedQuote, StringComparison.Ordinal)
            && current.EndsWith(EscapedQuote, StringComparison.Ordinal);
        var unquoted = quoted ? current.Replace(EscapedQuote, Quote) : current;
        quoted |= initial!.StartsWith(Quote, StringComparison.Ordinal);
        var comparison = quoted ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
        return !string.Equals(initial, unquoted, comparison);
    }
}
