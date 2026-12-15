namespace Snowflake.Data.Core.Dsn;

/// <summary>An sf_core connection parameter as the dotnet wrapper sees it.</summary>
/// <remarks>
/// <see cref="DsnParamsRegistry"/> holds one per parameter in its nested <c>CoreParams</c> class, generated from
/// <c>sf_params_spec</c>.
/// </remarks>
/// <param name="CanonicalName">The name the parameter is sent to sf_core under.</param>
/// <param name="DotnetName">The key the wrapper stores the parameter under, matched case-insensitively.</param>
/// <param name="AlternativeNames">The other names sf_core resolves to the parameter for the dotnet wrapper.</param>
/// <param name="ValueType">The type of value sf_core reads the parameter as.</param>
internal sealed record CoreParam(
    string CanonicalName,
    string DotnetName,
    IReadOnlyList<string> AlternativeNames,
    CoreValueType ValueType)
{
    /// <summary>Returns whether the wrapper may read the parameter's value as <paramref name="type"/>.</summary>
    /// <remarks>
    /// Every parameter may be read as text. Otherwise the type must hold the values sf_core reads: an integer parameter may
    /// also be read as a <see cref="TimeSpan"/> of whole seconds. A nullable type is accepted when its underlying type is.
    /// </remarks>
    internal bool Accepts(Type type)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        return type == typeof(string) || ValueType switch
        {
            CoreValueType.Int => type == typeof(int) || type == typeof(long) || type == typeof(TimeSpan),
            CoreValueType.Bool => type == typeof(bool),
            CoreValueType.Double => type == typeof(double),
            _ => false,
        };
    }
}
