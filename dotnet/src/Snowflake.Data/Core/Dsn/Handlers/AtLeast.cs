using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Raises a positive timeout below a minimum to that minimum, and logs a warning.</summary>
/// <remarks>Zero and <see cref="Timeout.InfiniteTimeSpan"/> are left unchanged.</remarks>
internal sealed class AtLeast : IDsnParamReadHandler<TimeSpan>
{
    private readonly TimeSpan _minimum;

    /// <summary>Creates a handler that raises a timeout below <paramref name="minimum"/>.</summary>
    internal AtLeast(TimeSpan minimum)
    {
        _minimum = minimum;
    }

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read)
    {
        if (read <= TimeSpan.Zero || read >= _minimum)
            return read;

        context.Logger.TimeoutRaisedToMinimum(context.ParamName, _minimum);
        return _minimum;
    }
}
