using Snowflake.Data.Compatibility;

namespace Snowflake.Data.Core.Session;

/// <summary>The one partition a session source serves.</summary>
internal sealed class PartitionBinding
{
    private ISnowflakeDbConnectionPoolPartition? _owner;

    /// <summary>Binds to <paramref name="owner"/>. Binding the partition that is already bound does nothing.</summary>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="owner"/> is null.</exception>
    /// <exception cref="ArgumentException">Thrown when another partition is already bound.</exception>
    internal void Bind(ISnowflakeDbConnectionPoolPartition owner)
    {
        ArgumentNullExceptionHelper.ThrowIfNull(owner, nameof(owner));
        var bound = Interlocked.CompareExchange(ref _owner, owner, null);
        if (bound is not null && !ReferenceEquals(bound, owner))
            throw new ArgumentException("A session source serves exactly one partition, and another partition already uses this one.", nameof(owner));
    }
}
