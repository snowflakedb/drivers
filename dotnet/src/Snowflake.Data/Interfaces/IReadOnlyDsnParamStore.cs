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
    /// The value read; <see langword="null"/> when the value is absent or empty and the parameter has no default, or
    /// when the value does not parse.
    /// </param>
    /// <param name="failures">
    /// Receives an invalid-value failure when the value does not parse, otherwise the failure of every validator that
    /// rejects the value; a rejection does not stop the validators after it.
    /// </param>
    /// <returns>
    /// <see langword="true"/> when a value was read and nothing was added to <paramref name="failures"/>;
    /// <see langword="false"/>, with nothing added, when the value is absent or empty and there is no default.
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
}
