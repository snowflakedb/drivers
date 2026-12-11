using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Dsn;

/// <summary>The default <see cref="IDsnHandler"/>, driven by a <see cref="DsnParamsRegistry"/> table.</summary>
/// <remarks>The handler keeps no state between calls, so one instance is shared by every builder.</remarks>
internal sealed class DsnHandler : IDsnHandler
{
    private readonly DsnValidator _validator = new();
    private readonly ILogger _logger;

    internal DsnHandler() : this(LoggerProvider.GetLogger<DsnHandler>())
    {
    }

    /// <summary>Creates a handler that logs to <paramref name="logger"/>.</summary>
    /// <remarks>The parameters applied are those of the table of each store the handler is given.</remarks>
    internal DsnHandler(ILogger logger)
    {
        _logger = logger;
    }

    internal static DsnHandler Instance { get; } = new();

    public void ApplyHandlers(string key, IDsnParamStore store) => ApplyHandlers(key, null, store);

    public bool Load(string connectionString, IDsnParamStore store)
    {
        var parsed = RawConnectionString.Parse(connectionString);
        var rawValues = RawConnectionString.Tokenize(connectionString, parsed, out var repeatedKeys);
        foreach (var pair in parsed)
        {
            if (repeatedKeys.Contains(pair.Key))
                _logger.RepeatedParameterUsesLastValue(pair.Key);

            store.SetValue(pair.Key, pair.Value);
            rawValues.TryGetValue(pair.Key, out var rawValue);
            ApplyHandlers(pair.Key, rawValue, store);
        }

        return RawConnectionString.Keys(connectionString)
            .Any(key => !store.Registry.TryGet(key, out var param) || param.Forwarding == DsnParamForwarding.Forwarded);
    }

    public IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store)
    {
        if (store is DsnParamStore { ResolvedBy: { } resolvedBy } && ReferenceEquals(resolvedBy, this))
            return store;

        var resolved = store.Copy().Freeze(this);
        var failures = _validator.RunValidators(resolved);
        return failures.Count == 0 ? resolved : throw failures[0];
    }

    public MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store) =>
        ForwardedOptions(Resolve(store));

    private void ApplyHandlers(string key, string? rawValue, IDsnParamStore store)
    {
        if (!store.Registry.TryGet(key, out var param) || param.WriteHandlers.Count == 0)
            return;

        var context = new DsnParamContext(param.Name, rawValue, _logger);
        foreach (var handler in param.WriteHandlers)
            handler.OnWrite(context, store);
    }

    private MapField<string, ConfigSetting> ForwardedOptions(IReadOnlyDsnParamStore resolved)
    {
        var options = new MapField<string, ConfigSetting>();
        foreach (var key in resolved.Keys)
        {
            if (!resolved.TryGetValue(key, out var value))
                continue;

            if (!resolved.Registry.TryGet(key, out var param))
                options[key] = new ConfigSetting { StringValue = value };
            else if (IsForwarded(param) && value.Length > 0)
                options[param.Name] = new ConfigSetting { StringValue = value };
        }

        return options;
    }

    private bool IsForwarded(DsnParam param)
    {
        switch (param.Forwarding)
        {
            case DsnParamForwarding.Unsupported:
                _logger.UnsupportedParameterIgnored(param.Name);
                return false;
            case DsnParamForwarding.Transposed:
                _logger.TransposedParameterNotSent(param.Name);
                return false;
            case DsnParamForwarding.WrapperOnly:
                _logger.WrapperOnlyParameterNotSent(param.Name);
                return false;
            default:
                return true;
        }
    }
}
