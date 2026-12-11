using Google.Protobuf.Collections;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

/// <summary>
/// A <see cref="DsnHandler"/> that resolves each store against a given table instead of the store's own table, for a
/// caller such as a connection that creates its stores on <see cref="DsnParamsRegistry.Instance"/>.
/// </summary>
internal sealed class RegistryDsnHandler : IDsnHandler
{
    private readonly DsnParamsRegistry _registry;
    private readonly DsnHandler _inner;

    internal RegistryDsnHandler(DsnParamsRegistry registry, DsnHandler inner)
    {
        _registry = registry;
        _inner = inner;
    }

    public void ApplyHandlers(string key, IDsnParamStore store) => _inner.ApplyHandlers(key, store);

    public bool Load(string connectionString, IDsnParamStore store) => _inner.Load(connectionString, store);

    public IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store)
    {
        if (ReferenceEquals(store.Registry, _registry))
            return _inner.Resolve(store);

        var withRegistry = new DsnParamStore(store.Logger, _registry);
        foreach (var key in store.Keys)
        {
            if (store.TryGetValue(key, out var value))
                withRegistry.SetValue(key, value);
        }

        return _inner.Resolve(withRegistry);
    }

    public MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store) => _inner.ToCoreOptions(Resolve(store));
}
