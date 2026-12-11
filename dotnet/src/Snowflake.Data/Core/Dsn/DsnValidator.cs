using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>Checks resolved connection-string parameters with the validators of their table.</summary>
internal sealed class DsnValidator
{
    /// <summary>Runs the validators of every parameter in the table of <paramref name="store"/> against it.</summary>
    /// <param name="store">Every parameter, after defaults and handlers.</param>
    /// <returns>The failures, in table order; empty when every value is accepted.</returns>
    internal IReadOnlyList<SnowflakeDriverException> RunValidators(IReadOnlyDsnParamStore store)
    {
        var collector = new FailureCollector(store);
        store.Registry.Accept(collector);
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
