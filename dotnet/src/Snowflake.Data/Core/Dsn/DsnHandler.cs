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
    private readonly DsnParamsRegistry _dsnParamsRegistry;
    private readonly DsnValidator _validator;
    private readonly ILogger _logger;

    internal DsnHandler() : this(DsnParamsRegistry.Instance, LoggerProvider.GetLogger<DsnHandler>())
    {
    }

    /// <summary>Creates a handler that applies, and validates with, the parameters of <paramref name="dsnParamsRegistry"/>.</summary>
    internal DsnHandler(DsnParamsRegistry dsnParamsRegistry, ILogger logger)
    {
        _dsnParamsRegistry = dsnParamsRegistry;
        _validator = new DsnValidator(dsnParamsRegistry);
        _logger = logger;
    }

    internal static DsnHandler Instance { get; } = new();

    public void ApplyHandlers(string key, IDsnParamStore store) => ApplyHandlers(key, null, store);

    public void Load(string connectionString, IDsnParamStore store)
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
    }

    public IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store)
    {
        if (store is DsnParamStore { ResolvedBy: { } resolvedBy } && ReferenceEquals(resolvedBy, this))
            return store;

        var resolved = DsnParamStore.Copy(store, _dsnParamsRegistry).Freeze(this);
        var failures = _validator.RunValidators(resolved);
        return failures.Count == 0 ? resolved : throw failures[0];
    }

    public MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store) => ForwardedOptions(Resolve(store));

    public bool HasConnectionDetails(IReadOnlyDsnParamStore store) => store.Keys.Any(key => !_dsnParamsRegistry.TryGet(key, out var param) || param.Forwarding == DsnParamForwarding.Forwarded);

    private void ApplyHandlers(string key, string? rawValue, IDsnParamStore store)
    {
        if (!_dsnParamsRegistry.TryGet(key, out var param) || param.WriteHandlers.Count == 0)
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
            if (!_dsnParamsRegistry.TryGet(key, out _) && resolved.TryGetValue(key, out var value))
                options[key] = new ConfigSetting { StringValue = value };
        }

        _dsnParamsRegistry.Accept(new RegisteredValueForwarder(resolved, HasConnectionDetails(resolved), options, _logger));
        return options;
    }

    /// <summary>
    /// Sends each <see cref="DsnParamForwarding.Forwarded"/> parameter of the registry under the parameter's name: the
    /// value its read handlers return, or the value the caller wrote when it has none. A parameter that is set but not
    /// forwarded is logged. An empty value is not sent, and no forwarded parameter is sent when the store sets no key sent
    /// to sf_core, so sf_core reads the connection from <c>connections.toml</c>.
    /// </summary>
    private sealed class RegisteredValueForwarder : IDsnParamVisitor
    {
        private readonly IReadOnlyDsnParamStore _resolved;
        private readonly bool _hasConnectionDetails;
        private readonly MapField<string, ConfigSetting> _options;
        private readonly ILogger _log;

        internal RegisteredValueForwarder(IReadOnlyDsnParamStore resolved, bool hasConnectionDetails,
            MapField<string, ConfigSetting> options, ILogger log)
        {
            _resolved = resolved;
            _hasConnectionDetails = hasConnectionDetails;
            _options = options;
            _log = log;
        }

        public void Visit<T>(DsnParam<T> param)
        {
            var isSet = _resolved.TryGetValue(param.Name, out var written);
            if (param.Forwarding != DsnParamForwarding.Forwarded)
            {
                if (isSet)
                    LogNotForwarded(param);

                return;
            }

            if (!_hasConnectionDetails)
                return;

            if (!param.HasReadHandlers)
            {
                if (isSet && written!.Length > 0)
                    _options[param.Name] = new ConfigSetting { StringValue = written };

                return;
            }

            if (!_resolved.TryReadValue(param, out var read, []))
                return;

            var value = DsnParser.Instance.FormatForCore(read);
            if (value.Length > 0)
                _options[param.Name] = new ConfigSetting { StringValue = value };
        }

        private void LogNotForwarded(DsnParam param)
        {
            switch (param.Forwarding)
            {
                case DsnParamForwarding.Unsupported:
                    _log.UnsupportedParameterIgnored(param.Name);
                    break;
                case DsnParamForwarding.Transposed:
                    _log.TransposedParameterNotSent(param.Name);
                    break;
                case DsnParamForwarding.WrapperOnly:
                    _log.WrapperOnlyParameterNotSent(param.Name);
                    break;
            }
        }
    }
}
