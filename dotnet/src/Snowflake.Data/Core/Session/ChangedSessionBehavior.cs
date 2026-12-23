namespace Snowflake.Data.Core.Session;

/// <summary>
/// What the connection pool does with a session whose database, schema, warehouse, or role differs, when its connection
/// closes, from the one it had after login. Set it with the <c>changedSession</c> connection string key.
/// </summary>
/// <remarks>
/// Only <c>USE DATABASE</c>, <c>USE SCHEMA</c>, <c>USE WAREHOUSE</c>, and <c>USE ROLE</c> count as a change. A session
/// changed by <c>USE SECONDARY ROLES</c>, by <c>ALTER SESSION SET</c> parameters such as <c>QUERY_TAG</c> or
/// <c>TIMEZONE</c>, by session variables set with <c>SET</c>, or by temporary objects is treated as unchanged and goes
/// back to the pool with those changes under either value.
/// </remarks>
public enum ChangedSessionBehavior
{
    /// <summary>
    /// The changed session goes back to the pool, and the next connection that receives it starts with the changed
    /// database, schema, warehouse, and role.
    /// </summary>
    OriginalPool,

    /// <summary>The changed session is closed instead of going back to the pool. This is the default.</summary>
    Destroy,
}
