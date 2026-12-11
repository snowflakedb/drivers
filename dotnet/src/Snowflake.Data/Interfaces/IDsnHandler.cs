using Google.Protobuf.Collections;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Interfaces;

/// <summary>
/// Applies the parameter table to a connection string held in an <see cref="IDsnParamStore"/>: normalizes values as
/// they are written, resolves defaults, validates, and builds the options sent to sf_core.
/// </summary>
internal interface IDsnHandler
{
    /// <summary>Runs the handlers of <paramref name="key"/>, after the caller wrote or removed it in <paramref name="store"/>.</summary>
    /// <remarks>The handlers receive no value as written; only <see cref="Load"/> passes one.</remarks>
    void ApplyHandlers(string key, IDsnParamStore store);

    /// <summary>
    /// Parses <paramref name="connectionString"/> and writes each key to <paramref name="store"/>, running its handlers
    /// with the value as written.
    /// </summary>
    /// <remarks>
    /// <paramref name="store"/> is expected to be empty; nothing is written when parsing fails. A key written more than
    /// once keeps its last value, and an error naming the key is logged.
    /// </remarks>
    /// <exception cref="SnowflakeDriverException">
    /// <see cref="SFError.INVALID_CONNECTION_STRING"/> when <paramref name="connectionString"/> is malformed.
    /// </exception>
    void Load(string connectionString, IDsnParamStore store);

    /// <summary>Adds the defaults <paramref name="store"/> lacks and runs every parameter's validators.</summary>
    /// <returns>
    /// A copy of <paramref name="store"/> with the defaults of forwarded parameters it left absent or empty, each written
    /// through the parameter's write handlers. Each parameter read from it runs its read handlers once, during
    /// validation or at the first read after it.
    /// </returns>
    /// <remarks>
    /// <paramref name="store"/> itself does not change. When <see cref="HasConnectionDetails"/> is <see langword="false"/>,
    /// no default is added, so the settings sf_core reads from <c>connections.toml</c> are not overridden. A store this
    /// handler already returned from <see cref="Resolve"/> is returned as is, so its validators and read handlers, and
    /// their warnings, do not run again.
    /// </remarks>
    /// <exception cref="SnowflakeDriverException">The first failure of the wrapper's validators.</exception>
    IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store);

    /// <summary>Resolves <paramref name="store"/> like <see cref="Resolve"/> and returns the options to send to sf_core.</summary>
    /// <remarks><paramref name="store"/> itself does not change.</remarks>
    /// <exception cref="SnowflakeDriverException">The first failure of the wrapper's validators.</exception>
    MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store);

    /// <summary>Whether <paramref name="store"/> sets a key that is sent to sf_core.</summary>
    /// <remarks>
    /// Keys the wrapper reads itself, such as the pool settings, or does not support do not count, so a connection
    /// string that sets only those keys reads its connection from <c>connections.toml</c>.
    /// </remarks>
    bool HasConnectionDetails(IReadOnlyDsnParamStore store);
}
