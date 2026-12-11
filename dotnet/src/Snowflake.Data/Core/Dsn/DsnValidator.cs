using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>Checks resolved connection-string parameters with the validators of a <see cref="DsnParamsRegistry"/> table.</summary>
internal sealed class DsnValidator
{
    private readonly DsnParamsRegistry _dsnParamsRegistry;

    /// <summary>Creates a validator for the parameters of <paramref name="dsnParamsRegistry"/>.</summary>
    internal DsnValidator(DsnParamsRegistry dsnParamsRegistry)
    {
        _dsnParamsRegistry = dsnParamsRegistry;
    }

    /// <summary>The validator of <see cref="DsnParamsRegistry.Instance"/>.</summary>
    internal static DsnValidator Instance { get; } = new(DsnParamsRegistry.Instance);

    /// <summary>Runs the validators of every parameter in the table against <paramref name="store"/>.</summary>
    /// <remarks>
    /// A parameter that is absent or empty and has no default is checked by
    /// <see cref="IDsnParamValidator{T}.TryValidateEmpty"/> instead of <see cref="IDsnParamValidator{T}.TryValidate"/>.
    /// </remarks>
    /// <param name="store">Every parameter, after defaults and handlers.</param>
    /// <returns>The failures, in table order; empty when every value is accepted.</returns>
    internal IReadOnlyList<SnowflakeDriverException> RunValidators(IReadOnlyDsnParamStore store)
    {
        var collector = new FailureCollector(store);
        _dsnParamsRegistry.Accept(collector);
        return collector.Failures;
    }

    private sealed class FailureCollector : IDsnParamVisitor
    {
        private readonly IReadOnlyDsnParamStore _store;

        internal FailureCollector(IReadOnlyDsnParamStore store)
        {
            _store = store;
        }

        internal List<SnowflakeDriverException> Failures { get; } = [];

        public void Visit<T>(DsnParam<T> param) => _store.TryRead(param, out _, Failures);
    }
}
