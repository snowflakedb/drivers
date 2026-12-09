using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects a minimum pool size above the maximum pool size with <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <remarks>
/// The rule is declared on <see cref="DsnParamsRegistry.MinPoolSize"/> only. Both pool sizes have defaults, so the rule runs
/// whichever of them the caller sets. The maximum is read without its validators, and the check is skipped when it
/// does not parse.
/// </remarks>
internal sealed class MinPoolSizeNotAboveMax : IDsnParamValidator<int>
{
    private const string Message = "MinPoolSize cannot be greater than MaxPoolSize.";

    private MinPoolSizeNotAboveMax()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static MinPoolSizeNotAboveMax Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, int read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = store.TryReadValue(DsnParamsRegistry.MaxPoolSize, out var max, []) && read > max
            ? new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, Message)
            : null;
        return error is null;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
}
