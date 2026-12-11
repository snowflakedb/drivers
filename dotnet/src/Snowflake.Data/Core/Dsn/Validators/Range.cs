using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects a <typeparamref name="T"/> below a minimum, or above an optional maximum, with
/// <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <typeparam name="T">The parameter's value type; a parameter of the nullable form accepts an absent value.</typeparam>
internal sealed class Range<T> : IDsnParamValidator<T>, IDsnParamValidator<T?>
    where T : struct, IComparable<T>
{
    private readonly T _minimum;
    private readonly T? _maximum;

    private Range(T minimum, T? maximum)
    {
        _minimum = minimum;
        _maximum = maximum;
    }

    /// <summary>Accepts a value of zero or above.</summary>
    internal static Range<T> NonNegative { get; } = new(default, null);

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, T read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        var accepted = read.CompareTo(_minimum) >= 0 && (_maximum is not { } maximum || read.CompareTo(maximum) <= 0);
        error = accepted ? null : new(SFError.INVALID_CONNECTION_STRING, null, $"Invalid value of parameter {context.ParamName}.");
        return error is null;
    }

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, T? read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        if (read is { } value)
            return TryValidate(context, store, value, out error);

        error = null;
        return true;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;

    /// <summary>Accepts a value of <paramref name="minimum"/> or above.</summary>
    internal static Range<T> AtLeast(T minimum) => new(minimum, null);

    /// <summary>Accepts a value from <paramref name="minimum"/> to <paramref name="maximum"/>, both included.</summary>
    internal static Range<T> Between(T minimum, T maximum) => new(minimum, maximum);
}
