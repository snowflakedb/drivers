using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>The parameters of one connection string and the options a session opened with them sends to sf_core.</summary>
/// <remarks>
/// The parameters are resolved and validated once, when the instance is created, before any session handle exists.
/// sf_core's warnings about them are logged to <see cref="Logger"/>.
/// </remarks>
internal sealed class SessionOptions
{
    private SessionOptions(IReadOnlyDsnParamStore parameters, MapField<string, ConfigSetting> coreOptions, bool noConnectionDetails)
    {
        Parameters = parameters;
        CoreOptions = coreOptions;
        NoConnectionDetails = noConnectionDetails;
    }

    /// <summary>The parameters as resolved and validated by the handler that loaded them.</summary>
    internal IReadOnlyDsnParamStore Parameters { get; }

    /// <summary>The options sent to sf_core.</summary>
    internal MapField<string, ConfigSetting> CoreOptions { get; }

    /// <summary>
    /// True when the connection string sets no key that is sent to sf_core, so sf_core reads the default connection
    /// profile.
    /// </summary>
    internal bool NoConnectionDetails { get; }

    /// <summary>The logger the parameters were loaded with.</summary>
    internal ILogger Logger => Parameters.Logger;

    /// <summary>Loads <paramref name="connectionString"/> with <paramref name="handler"/> and resolves its options.</summary>
    /// <exception cref="SnowflakeDriverException">The connection string is malformed or a parameter is invalid.</exception>
    internal static SessionOptions Load(IDsnHandler handler, string connectionString, ILogger logger)
    {
        var store = new DsnParamStore(logger);
        handler.Load(connectionString, store);
        var resolved = handler.Resolve(store);
        return new SessionOptions(resolved, handler.ToCoreOptions(resolved), !store.HasConnectionDetails());
    }
}
