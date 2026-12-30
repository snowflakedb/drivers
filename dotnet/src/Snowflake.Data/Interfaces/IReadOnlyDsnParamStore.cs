using System.Diagnostics.CodeAnalysis;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Interfaces;

/// <summary>Read access to the parameters of a connection string.</summary>
internal interface IReadOnlyDsnParamStore
{
    /// <summary>Gets the logger that <see cref="TryRead{T}"/> and the read handlers log to.</summary>
    ILogger Logger { get; }

    /// <summary>Gets the table of parameters the store's values belong to, which the rules look up their dependencies in.</summary>
    DsnParamsRegistry Registry { get; }

    /// <summary>Gets the keys that are set.</summary>
    IEnumerable<string> Keys { get; }

    /// <summary>Gets the value of <paramref name="key"/>, matched case-insensitively.</summary>
    /// <returns><see langword="true"/> when the parameter is set.</returns>
    bool TryGetValue(string key, [NotNullWhen(true)] out string? value);

    /// <summary>Reads <paramref name="param"/>; see <see cref="TryRead{T}"/>.</summary>
    /// <exception cref="SnowflakeDriverException">
    /// The first failure <see cref="TryRead{T}"/> reports, or <see cref="SFError.INTERNAL_ERROR"/> when the value is
    /// absent or empty and the parameter has no default.
    /// </exception>
    T Read<T>(DsnParam<T> param);

    /// <summary>
    /// Reads <paramref name="param"/>: parses its value with its parser, or uses its <see cref="DsnParam{T}.Default"/>
    /// when the value is absent or empty; passes the result through its read handlers in order; and checks it with its
    /// validators.
    /// </summary>
    /// <remarks>An empty value that falls back to the default is logged as a warning to <see cref="Logger"/>.</remarks>
    /// <param name="param">The parameter to read.</param>
    /// <param name="read">
    /// The value read; <see langword="null"/> when the value is absent or empty and the parameter has no default and its
    /// read handlers, if any, return <see langword="null"/>, or when the value does not parse.
    /// </param>
    /// <param name="failures">
    /// Receives an invalid-value failure when the value does not parse; otherwise the failure of every validator that
    /// rejects the value. A rejection does not stop the validators after it.
    /// </param>
    /// <returns>
    /// <see langword="true"/> when a value was read and nothing was added to <paramref name="failures"/>;
    /// <see langword="false"/> otherwise. For an absent or empty value with no default, the result is
    /// <see langword="false"/> even when nothing was added to <paramref name="failures"/>.
    /// </returns>
    bool TryRead<T>(DsnParam<T> param, [MaybeNullWhen(false)] out T read, List<SnowflakeDriverException> failures);

    /// <summary>
    /// Reads <paramref name="param"/> like <see cref="TryRead{T}"/> but without running its validators, so that a
    /// validator can read another parameter without that parameter's validators reading it back.
    /// </summary>
    /// <returns>
    /// <see langword="true"/> when a value was read; <see langword="false"/> when the value is absent or empty and there
    /// is no default, or when it does not parse, in which case an invalid-value failure is added to
    /// <paramref name="failures"/>.
    /// </returns>
    bool TryReadValue<T>(DsnParam<T> param, [MaybeNullWhen(false)] out T read, List<SnowflakeDriverException> failures);

    /// <summary>Copies the store with the value of every forwarded parameter as sf_core takes it.</summary>
    /// <remarks>
    /// <para>
    /// A forwarded parameter without read handlers that the store leaves absent or empty gets its default, written
    /// through its write handlers. Then each forwarded parameter with read handlers gets what those handlers read, which
    /// falls back to its default when the store leaves it absent. Both are formatted by
    /// <see cref="DsnParser.FormatForCore{T}"/>.
    /// </para>
    /// <para>
    /// The defaults are written first, so a read handler sees them. A parameter with read handlers gets no default
    /// written, so its own read handlers still see whether the caller set it. The copy keeps the outcome of each read
    /// along the way, so no read handler runs again when the copy is read.
    /// </para>
    /// <para>
    /// When the store sets no key that is sent to sf_core, sf_core reads the connection from <c>connections.toml</c>, and
    /// a value sent with the options overrides the file. No default is written then, and a parameter with read handlers
    /// gets what they read only when it has no default, so the copy holds only what the caller supplies, such as
    /// <c>client_telemetry_optin</c> read from CLIENT_TELEMETRY_ENABLED, or a flush setting from
    /// <see cref="Snowflake.Data.Telemetry.SessionTelemetryModuleFacade"/>. The store itself does not change.
    /// </para>
    /// </remarks>
    /// <returns>A writable copy that uses the same <see cref="Logger"/> and <see cref="Registry"/>.</returns>
    DsnParamStore Copy();
}
