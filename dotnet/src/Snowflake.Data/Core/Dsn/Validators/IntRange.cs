using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>Rejects an <see cref="int"/> below a minimum with <see cref="SFError.INVALID_CONNECTION_STRING"/>.</summary>
internal sealed class IntRange : IDsnParamValidator<int>
{
    private readonly int _minimum;

    private IntRange(int minimum)
    {
        _minimum = minimum;
    }

    /// <summary>Accepts an integer above zero.</summary>
    internal static IntRange Positive { get; } = new(1);

    /// <summary>Accepts an integer of zero or above.</summary>
    internal static IntRange NonNegative { get; } = new(0);

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, int read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read >= _minimum ? null : new(SFError.INVALID_CONNECTION_STRING, null, $"Invalid value of parameter {context.ParamName}.");
        return error is null;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
}
