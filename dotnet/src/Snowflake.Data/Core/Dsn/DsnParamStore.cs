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
    private volatile bool _isReadOnly;

    /// <summary>Creates an empty store.</summary>
    /// <param name="logger">The store's <see cref="Logger"/>.</param>
    internal DsnParamStore(ILogger logger)
    {
        Logger = logger;
    }

    /// <summary>Creates a store holding a copy of <paramref name="source"/>.</summary>
    private DsnParamStore(IReadOnlyDsnParamStore source)
    {
        Logger = source.Logger;

        foreach (var key in source.Keys)
        {
            if (source.TryGetValue(key, out var value))
                _values[key] = value;
        }
    }

    public ILogger Logger { get; }

    public IEnumerable<string> Keys => _values.Keys;

    /// <summary>The handler that resolved and validated this store, or null when no handler did.</summary>
    internal IDsnHandler? ResolvedBy { get; private set; }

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

    public bool HasConnectionDetails() => Keys.Any(key => !DsnParamsRegistry.Instance.TryGet(key, out var param) || param.Forwarding == DsnParamForwarding.Forwarded);

    /// <summary>Copies <paramref name="source"/> with the value of every forwarded parameter as sf_core takes it.</summary>
    /// <remarks>
    /// <para>
    /// A forwarded parameter without read handlers that <paramref name="source"/> leaves absent or empty gets its default,
    /// written through its write handlers. Then each forwarded parameter with read handlers gets what those handlers read,
    /// which falls back to its default when <paramref name="source"/> leaves it absent. Both are formatted by
    /// <see cref="DsnParser.FormatForCore{T}"/>.
    /// </para>
    /// <para>
    /// The defaults are written first, so a read handler sees them. A parameter with read handlers gets no default
    /// written, so its own read handlers still see whether the caller set it. The copy keeps the outcome of each read
    /// along the way, so no read handler runs again when the copy is read.
    /// </para>
    /// <para>
    /// Nothing is written when <paramref name="source"/> sets no key: sf_core then reads the connection from
    /// <c>connections.toml</c>, and a value sent with the options would override the file.
    /// </para>
    /// </remarks>
    internal static DsnParamStore Copy(IReadOnlyDsnParamStore source, DsnParamsRegistry registry)
    {
        var copy = new DsnParamStore(source);
        if (!copy.HasConnectionDetails())
            return copy;

        registry.Accept(new DefaultWriter(copy));
        var reader = new DsnParamStore(copy) { _isReadOnly = true };
        registry.Accept(new ReadKeeper(reader, copy));

        foreach (var memo in reader._memos)
            copy._memos.TryAdd(memo.Key, memo.Value);

        return copy;
    }

    /// <summary>Makes this store read-only and returns this same instance.</summary>
    /// <param name="resolvedBy">The store's <see cref="ResolvedBy"/>.</param>
    /// <remarks>
    /// Every later <see cref="SetValue"/> or <see cref="RemoveKey"/> on this store throws, and each parameter's first read
    /// is kept for the reads after it.
    /// </remarks>
    internal IReadOnlyDsnParamStore Freeze(IDsnHandler? resolvedBy = null)
    {
        ResolvedBy = resolvedBy;
        _isReadOnly = true;
        return this;
    }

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

            if (param.Default is null && !param.HasReadHandlers)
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
        read = param.ReadHandlers.Aggregate(read!, (current, handler) => handler.OnRead(context, this, current));

        return read is not null;
    }

    /// <summary>The outcome of reading one parameter.</summary>
    /// <param name="Found">Whether a value was read.</param>
    /// <param name="Value">The value read; <see langword="null"/> when <paramref name="Found"/> is <see langword="false"/>.</param>
    /// <param name="Failures">The failures the read reported.</param>
    private sealed record ParamMemo(bool Found, object? Value, IReadOnlyList<SnowflakeDriverException> Failures);

    private sealed class DefaultWriter : IDsnParamVisitor
    {
        private readonly DsnParamStore _store;

        internal DefaultWriter(DsnParamStore store)
        {
            _store = store;
        }

        public void Visit<T>(DsnParam<T> param)
        {
            if (param is not { Forwarding: DsnParamForwarding.Forwarded, ReadHandlers.Count: 0, Default: { } fallback }
                || (_store.TryGetValue(param.Name, out var current) && current.Length != 0))
                return;

            _store.SetValue(param.Name, DsnParser.Instance.FormatForCore(fallback));
            var context = new DsnParamContext(param.Name, null, _store.Logger);
            foreach (var handler in param.WriteHandlers)
                handler.OnWrite(context, _store);
        }
    }

    private sealed class ReadKeeper : IDsnParamVisitor
    {
        private readonly DsnParamStore _reader;
        private readonly DsnParamStore _copy;

        internal ReadKeeper(DsnParamStore reader, DsnParamStore copy)
        {
            _reader = reader;
            _copy = copy;
        }

        public void Visit<T>(DsnParam<T> param)
        {
            if (param.Forwarding != DsnParamForwarding.Forwarded || param.ReadHandlers.Count == 0)
                return;

            var failures = new List<SnowflakeDriverException>();
            var found = _reader.TryReadValue(param, out var read, failures);
            var memo = new ParamMemo(found, read, failures);
            _copy._memos[param] = new Lazy<ParamMemo>(() => memo);
            if (found)
                _copy._values[param.Name] = DsnParser.Instance.FormatForCore(read);
        }
    }
}
