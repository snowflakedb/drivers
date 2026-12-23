using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn;

/// <summary>
/// Reads one <see cref="ConnectionPoolConfig"/> from a connection string.
/// </summary>
/// <remarks>
/// The parameters are resolved and validated by <see cref="IDsnHandler.Resolve"/>, as for a connection, and each value
/// is then read through its parameter in <see cref="DsnParamsRegistry"/>, which defines its default, format and read handlers.
/// This class adds one warning, for a zero wait for an idle session.
/// TODO(SNOW-4534213): the pool enforces every value except <see cref="ConnectionPoolConfig.ConnectionTimeout"/>, which
/// it only reports; opening a session is not bounded by it yet.
/// </remarks>
internal sealed class ConnectionPoolConfigParser : IConnectionPoolConfigParser
{
    private readonly IDsnHandler _handler;
    private readonly ILogger _logger;

    /// <summary>Creates a parser that resolves parameters with <paramref name="handler"/>.</summary>
    /// <param name="handler">Parses, resolves and validates the parameters.</param>
    /// <param name="logger">Receives the idle-session warning, and the store's events when parsing a string.</param>
    internal ConnectionPoolConfigParser(IDsnHandler handler, ILogger logger)
    {
        _handler = handler;
        _logger = logger;

        Config = Parse(new DsnParamStore(_logger));
    }

    public ConnectionPoolConfig Config { get; }

    /// <summary>The parser of <see cref="DsnParamsRegistry.Instance"/>.</summary>
    internal static IConnectionPoolConfigParser Instance { get; } =
        new ConnectionPoolConfigParser(DsnHandler.Instance, LoggerProvider.GetLogger<ConnectionPoolConfigParser>());

    /// <summary>The configuration of a connection string that sets no pool key.</summary>
    internal static ConnectionPoolConfig Default { get; } = Instance.Config;

    /// <summary>Reads the pool settings in <paramref name="connectionString"/>.</summary>
    /// <exception cref="SnowflakeDriverException">
    /// A parameter is invalid, or the connection string cannot be parsed.
    /// </exception>
    public ConnectionPoolConfig Parse(string connectionString)
    {
        var store = new DsnParamStore(_logger);
        _handler.Load(connectionString, store);
        return Parse(store);
    }

    /// <summary>Reads the pool settings in <paramref name="store"/>.</summary>
    /// <exception cref="SnowflakeDriverException">A parameter is invalid.</exception>
    public ConnectionPoolConfig Parse(IReadOnlyDsnParamStore store)
    {
        var resolved = _handler.Resolve(store);
        var waiting = Read<TimeSpan>(resolved, DsnParamsRegistry.WaitingForIdleSessionTimeoutName);
        if (waiting == TimeSpan.Zero)
            _logger.IdleSessionWaitIsZero();

        return new ConnectionPoolConfig(
            MaxPoolSize: Read<int>(resolved, DsnParamsRegistry.MaxPoolSizeName),
            MinPoolSize: Read<int>(resolved, DsnParamsRegistry.MinPoolSizeName),
            ChangedSession: Read<ChangedSessionBehavior>(resolved, DsnParamsRegistry.ChangedSessionName),
            WaitingForIdleSessionTimeout: waiting,
            ExpirationTimeout: Read<TimeSpan>(resolved, DsnParamsRegistry.ExpirationTimeoutName),
            PoolingEnabled: Read<bool>(resolved, DsnParamsRegistry.PoolingEnabledName),
            ConnectionTimeout: Read<TimeSpan>(resolved, DsnParamsRegistry.ConnectionTimeoutName));
    }

    /// <summary>Reads the parameter named <paramref name="name"/>, which the table of <paramref name="store"/> must hold.</summary>
    private static T Read<T>(IReadOnlyDsnParamStore store, string name) => store.Read(store.Registry.Get<T>(name));
}
