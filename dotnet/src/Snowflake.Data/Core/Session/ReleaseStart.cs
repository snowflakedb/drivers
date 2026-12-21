namespace Snowflake.Data.Core.Session;

/// <summary>What <see cref="PooledSession.BeginRelease"/> found when it tried to start a release.</summary>
internal enum ReleaseStart
{
    /// <summary>The session was checked out, and the release has begun.</summary>
    Begun,

    /// <summary>Another release or a discard of the session is running. No release has begun.</summary>
    InProgress,

    /// <summary>The session is no longer checked out. No release has begun.</summary>
    NotCheckedOut,
}
