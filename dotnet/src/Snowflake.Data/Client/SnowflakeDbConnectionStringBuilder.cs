using System.Data.Common;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Client;

/// <summary>Builds and parses Snowflake connection strings.</summary>
/// <remarks>
/// Keys are matched case-insensitively. For backward compatibility, writing a key normalizes some values, for example
/// by removing whitespace around a boolean, but never checks them; opening a connection does.
/// </remarks>
public class SnowflakeDbConnectionStringBuilder : DbConnectionStringBuilder
{
    private readonly IDsnHandler _handler;
    private readonly IDsnParamStore _store;

    public SnowflakeDbConnectionStringBuilder()
        : this(DsnHandler.Instance)
    {
    }

    internal SnowflakeDbConnectionStringBuilder(IDsnHandler handler)
    {
        _handler = handler;
        _store = new BuilderParamStore(this);
    }

    /// <summary>Gets or sets the value of <paramref name="keyword"/>.</summary>
    /// <remarks>
    /// Setting a value applies the parameter's normalization, for example removing whitespace around a boolean.
    /// Setting <see langword="null"/> removes the key.
    /// </remarks>
    [AllowNull]
    public override object this[string keyword]
    {
        get => base[keyword];
        set
        {
            if (value is null)
            {
                Remove(keyword);
                return;
            }

            base[keyword] = value;
            _handler.ApplyHandlers(keyword, _store);
        }
    }

    /// <summary>Removes <paramref name="keyword"/>. No other key is changed, because no value is derived when a key is written.</summary>
    /// <returns><see langword="true"/> when the key was set.</returns>
    public override bool Remove(string keyword) => base.Remove(keyword);

    private void SetBaseValue(string keyword, string value) => base[keyword] = value;

    private void RemoveBaseKey(string keyword) => base.Remove(keyword);

    /// <summary>The builder's own keys and values, as handlers see them.</summary>
    /// <remarks>Writes go to the base builder directly, so they do not run handlers again.</remarks>
    private sealed class BuilderParamStore : IDsnParamStore
    {
        private readonly SnowflakeDbConnectionStringBuilder _builder;

        internal BuilderParamStore(SnowflakeDbConnectionStringBuilder builder)
        {
            _builder = builder;
        }

        public DsnParamsRegistry Registry => DsnParamsRegistry.Instance;

        public IEnumerable<string> Keys => _builder.Keys.Cast<string>().ToList();

        public bool TryGetValue(string key, [NotNullWhen(true)] out string? value)
        {
            value = _builder.TryGetValue(key, out var stored) ? Convert.ToString(stored, CultureInfo.InvariantCulture) : null;
            return value is not null;
        }

        public void SetValue(string key, string value) => _builder.SetBaseValue(key, value);

        public void RemoveKey(string key) => _builder.RemoveBaseKey(key);
    }
}
