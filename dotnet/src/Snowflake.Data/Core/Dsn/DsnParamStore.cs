using System.Collections.Concurrent;
using System.Diagnostics.CodeAnalysis;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn;

/// <summary>An <see cref="IDsnParamStore"/> and <see cref="IReadOnlyDsnParamStore"/> backed by a case-insensitive dictionary.</summary>
/// <remarks>
/// A read-only store keeps the outcome of each parameter's first <see cref="TryReadValue{T}"/>, so its read handlers,
/// and the warning for an empty value, run once however many validators and consumers read the parameter.
/// </remarks>
internal sealed class DsnParamStore : IDsnParamStore, IReadOnlyDsnParamStore
{
    private readonly ConcurrentDictionary<string, string> _values = new(StringComparer.OrdinalIgnoreCase);
    private readonly ConcurrentDictionary<DsnParam, Lazy<ParamMemo>> _memos = [];
    private readonly bool _isReadOnly;

    /// <summary>Creates an empty store.</summary>
    /// <param name="logger">The store's <see cref="Logger"/>.</param>
    internal DsnParamStore(ILogger logger)
    {
        Logger = logger;
    }

    /// <summary>Creates a store holding a copy of <paramref name="source"/>.</summary>
    internal DsnParamStore(IReadOnlyDsnParamStore source) : this(source, false)
    { }

    private DsnParamStore(IReadOnlyDsnParamStore source, bool isReadOnly)
    {
        Logger = source.Logger;
        _isReadOnly = isReadOnly;

        foreach (var key in source.Keys)
        {
            if (source.TryGetValue(key, out var value))
                _values[key] = value;
        }
    }

    public ILogger Logger { get; }

    public IEnumerable<string> Keys => _values.Keys;

    public bool TryGetValue(string key, [NotNullWhen(true)] out string? value) => _values.TryGetValue(key, out value);

    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when the store is read-only.</exception>
    public void SetValue(string key, string value)
    {
        if (_isReadOnly)
            throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "The parameters are read-only.");

        _values[key] = value;
    }

    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when the store is read-only.</exception>
    public void RemoveKey(string key)
    {
        if (_isReadOnly)
            throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "The parameters are read-only.");

        _values.TryRemove(key, out _);
    }

    public T Read<T>(DsnParam<T> param)
    {
        var failures = new List<SnowflakeDriverException>();
        if (TryRead(param, out var read, failures))
            return read;

        throw failures.Count > 0
            ? failures[0]
            : new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, $"Parameter {param.Name} is not set and has no default.");
    }

    public bool TryRead<T>(DsnParam<T> param, [MaybeNullWhen(false)] out T read, List<SnowflakeDriverException> failures)
    {
        var context = new DsnParamContext(param.Name, null, Logger);
        var failuresBefore = failures.Count;
        var readValue = TryReadValue(param, out read, failures);
        if (!readValue && failures.Count != failuresBefore)
            return false;

        var accepted = true;
        SnowflakeDriverException? error = null;
        foreach (var validator in param.Validators)
        {
            if (readValue && validator.TryValidate(context, this, read!, out error))
                continue;

            if (!readValue && validator.TryValidateEmpty(context, this, ref error))
                continue;

            failures.Add(error!);
            accepted = false;
        }

        return readValue && accepted;
    }

    /// <remarks>
    /// On a read-only store, the outcome of the first read is kept and returned by later reads, so the read handlers
    /// run once.
    /// </remarks>
    public bool TryReadValue<T>(DsnParam<T> param, [MaybeNullWhen(false)] out T read, List<SnowflakeDriverException> failures)
    {
        if (!_isReadOnly)
            return ReadValue(param, out read, failures);

        var outcome = _memos
            .GetOrAdd(param, static (_, arg) => new Lazy<ParamMemo>(() => arg.Store.ReadMemo(arg.Param)), (Store: this, Param: param))
            .Value;

        failures.AddRange(outcome.Failures);
        read = outcome.Found ? (T)outcome.Value! : default;
        return outcome.Found;
    }

    /// <summary>
    /// Returns a read-only copy of the store's current values that keeps the outcome of each parameter's first read.
    /// </summary>
    /// <remarks>Later writes to this store do not reach the copy.</remarks>
    internal IReadOnlyDsnParamStore GetMemento() => new DsnParamStore(this, true);

    private ParamMemo ReadMemo<T>(DsnParam<T> param)
    {
        var readFailures = new List<SnowflakeDriverException>();
        var found = ReadValue(param, out var value, readFailures);
        return new ParamMemo(found, value, readFailures);
    }

    private bool ReadValue<T>(DsnParam<T> param, [MaybeNullWhen(false)] out T read, List<SnowflakeDriverException> failures)
    {
        read = default;
        if (!TryGetValue(param.Name, out var raw) || raw.Length == 0)
        {
            if (raw is not null && param.Default is not null)
                Logger.EmptyParameterUsesDefault(param.Name);

            if (param.Default is null)
                return false;

            read = param.Default;
        }
        else if (DsnParser.Instance.TryParse<T>(raw, out var value))
        {
            read = value;
        }
        else
        {
            failures.Add(new(SFError.INVALID_CONNECTION_STRING, null, $"Invalid value of parameter {param.Name}."));
            return false;
        }

        var context = new DsnParamContext(param.Name, null, Logger);
        read = param.ReadHandlers.Aggregate(read, (current, handler) => handler.OnRead(context, this, current));

        return true;
    }

    /// <summary>The outcome of reading one parameter.</summary>
    /// <param name="Found">Whether a value was read.</param>
    /// <param name="Value">The value read; <see langword="null"/> when <paramref name="Found"/> is <see langword="false"/>.</param>
    /// <param name="Failures">The failures the read reported.</param>
    private sealed record ParamMemo(bool Found, object? Value, IReadOnlyList<SnowflakeDriverException> Failures);
}
