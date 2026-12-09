using System.Diagnostics.CodeAnalysis;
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

    /// <inheritdoc />
    public void ApplyHandlers(string key, IDsnParamStore store) => ApplyHandlers(key, null, store);

    /// <inheritdoc />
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

    /// <inheritdoc />
    public IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store)
    {
        var resolved = WithDefaults(store).GetMemento();
        var failures = _validator.RunValidators(resolved);
        return failures.Count == 0 ? resolved : throw failures[0];
    }

    /// <inheritdoc />
    public MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store) => ForwardedOptions(Resolve(store));

    private void ApplyHandlers(string key, string? rawValue, IDsnParamStore store)
    {
        if (!_dsnParamsRegistry.TryGet(key, out var param) || param.WriteHandlers.Count == 0)
            return;

        var context = new DsnParamContext(param.Name, rawValue, _logger);
        foreach (var handler in param.WriteHandlers)
            handler.OnWrite(context, store);
    }

    private DsnParamStore WithDefaults(IReadOnlyDsnParamStore store)
    {
        var resolved = new DsnParamStore(store);
        _dsnParamsRegistry.Accept(new DefaultWriter(this, resolved));
        return resolved;
    }

    private MapField<string, ConfigSetting> ForwardedOptions(IReadOnlyDsnParamStore resolved)
    {
        var options = new MapField<string, ConfigSetting>();
        foreach (var key in resolved.Keys)
        {
            if (resolved.TryGetValue(key, out var value) && IsForwarded(key))
                options[key] = new ConfigSetting { StringValue = value };
        }

        return options;
    }

    private bool IsForwarded(string key)
    {
        if (!_dsnParamsRegistry.TryGet(key, out var param))
            return true;

        switch (param.Forwarding)
        {
            case DsnParamForwarding.Unsupported:
                _logger.UnsupportedParameterIgnored(key);
                return false;
            case DsnParamForwarding.Transposed:
                _logger.TransposedParameterNotSent(key);
                return false;
            case DsnParamForwarding.WrapperOnly:
                _logger.WrapperOnlyParameterNotSent(key);
                return false;
            default:
                return true;
        }
    }

    /// <summary>Gets the default of <paramref name="param"/> to send to sf_core when the caller did not set it.</summary>
    /// <returns>
    /// <see langword="true"/> when the parameter is <see cref="DsnParamForwarding.Forwarded"/> and has a default, which
    /// <paramref name="value"/> holds formatted by the parameter's parser.
    /// </returns>
    private static bool TryGetForwardedDefault<T>(DsnParam<T> param, [NotNullWhen(true)] out string? value)
    {
        value = param is { Forwarding: DsnParamForwarding.Forwarded, Default: { } fallback } ? DsnParser.Instance.Format(fallback) : null;
        return value is not null;
    }

    private sealed class DefaultWriter : IDsnParamVisitor
    {
        private readonly DsnHandler _handler;
        private readonly DsnParamStore _resolved;

        internal DefaultWriter(DsnHandler handler, DsnParamStore resolved)
        {
            _handler = handler;
            _resolved = resolved;
        }

        public void Visit<T>(DsnParam<T> param)
        {
            if (_resolved.TryGetValue(param.Name, out _) || !TryGetForwardedDefault(param, out var value))
                return;

            _resolved.SetValue(param.Name, value);
            _handler.ApplyHandlers(param.Name, _resolved);
        }
    }
}
