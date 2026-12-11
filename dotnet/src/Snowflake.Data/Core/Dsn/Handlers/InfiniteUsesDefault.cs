using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Reads a negative timeout as the parameter's default, and rounds a finite timeout up to whole seconds.</summary>
/// <remarks>
/// For backward compatibility, the old driver left the abort request on its default bound when the timeout was
/// negative. The handler goes last in a parameter's read handlers, because the value it returns is the one sent to
/// sf_core.
/// </remarks>
internal sealed class InfiniteUsesDefault : IDsnParamReadHandler<TimeSpan>
{
    private readonly TimeSpan _default;

    /// <summary>Creates a handler that reads a negative timeout as <paramref name="defaultTimeout"/>.</summary>
    internal InfiniteUsesDefault(TimeSpan defaultTimeout)
    {
        _default = defaultTimeout;
    }

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read) =>
        read == Timeout.InfiniteTimeSpan ? _default : TimeSpan.FromSeconds(Math.Ceiling(read.TotalSeconds));
}
