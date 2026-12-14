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
    /// <remarks>
    /// The handlers receive no value as written; only <see cref="Load"/> passes one. A key that is an alias of a
    /// parameter runs no handlers; <see cref="Load"/> writes it under the parameter's name and runs them then.
    /// </remarks>
    void ApplyHandlers(string key, IDsnParamStore store);

    /// <summary>
    /// Parses <paramref name="connectionString"/> and writes each key to <paramref name="store"/>, running its handlers
    /// with the value as written.
    /// </summary>
    /// <returns>
    /// <see langword="true"/> when <paramref name="connectionString"/> has at least one key that is sent to sf_core, even
    /// one with an empty value. Keys the wrapper reads itself, such as the pool settings, or does not support do not
    /// count. Write handlers may remove keys from <paramref name="store"/> afterwards, so this is decided before they run.
    /// </returns>
    /// <remarks>
    /// <paramref name="store"/> is expected to be empty; nothing is written when parsing fails. A key written more than
    /// once keeps its last value, and an error naming the key is logged. A key that is an alias of a parameter is
    /// written under the parameter's name.
    /// </remarks>
    /// <exception cref="SnowflakeDriverException">
    /// <see cref="SFError.INVALID_CONNECTION_STRING"/> when <paramref name="connectionString"/> is malformed, or when it
    /// sets a parameter under more than one of its names.
    /// </exception>
    bool Load(string connectionString, IDsnParamStore store);

    /// <summary>Adds the defaults <paramref name="store"/> lacks and runs every parameter's validators.</summary>
    /// <returns>
    /// A copy of <paramref name="store"/> with the defaults of forwarded parameters it left absent or empty, each written
    /// through the parameter's write handlers. Each parameter read from it runs its read handlers once, during
    /// validation or at the first read after it.
    /// </returns>
    /// <remarks>
    /// <paramref name="store"/> itself does not change. When <paramref name="store"/> sets no key that is sent to sf_core,
    /// no default is added, so the settings sf_core reads from <c>connections.toml</c> are not overridden.
    /// </remarks>
    /// <exception cref="SnowflakeDriverException">The first failure of the wrapper's validators.</exception>
    IReadOnlyDsnParamStore Resolve(IReadOnlyDsnParamStore store);

    /// <summary>Resolves <paramref name="store"/> like <see cref="Resolve"/> and returns the options to send to sf_core.</summary>
    /// <remarks><paramref name="store"/> itself does not change.</remarks>
    /// <exception cref="SnowflakeDriverException">The first failure of the wrapper's validators.</exception>
    MapField<string, ConfigSetting> ToCoreOptions(IReadOnlyDsnParamStore store);
}
