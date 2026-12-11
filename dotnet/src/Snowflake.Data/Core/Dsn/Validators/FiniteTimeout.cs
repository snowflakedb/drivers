using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>Rejects <see cref="Timeout.InfiniteTimeSpan"/> with <see cref="SFError.INVALID_CONNECTION_STRING"/>.</summary>
internal sealed class FiniteTimeout : IDsnParamValidator<TimeSpan>
{
    private FiniteTimeout()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static FiniteTimeout Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read != Timeout.InfiniteTimeSpan
            ? null
            : new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, $"{context.ParamName} cannot be infinite.");
        return error is null;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
}
