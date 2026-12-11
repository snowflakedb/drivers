using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Raises a retry count between 1 and 6 to 7, and logs a warning for it and for zero.</summary>
/// <remarks>
/// For backward compatibility, zero and negative counts are left unchanged and mean no limit; see
/// <see cref="AttemptsFromLegacyRetryKeys"/>.
/// </remarks>
internal sealed class ClampMaxHttpRetries : IDsnParamReadHandler<int>
{
    internal const int MinimumRetries = 7;

    private ClampMaxHttpRetries()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static ClampMaxHttpRetries Instance { get; } = new();

    public int OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, int read)
    {
        if (read == 0)
        {
            context.Logger.MaxHttpRetriesIsZero(context.ParamName);
            return read;
        }

        if (read is > 0 and < MinimumRetries)
        {
            context.Logger.MaxHttpRetriesRaisedToMinimum(context.ParamName, MinimumRetries);
            return MinimumRetries;
        }

        return read;
    }
}
