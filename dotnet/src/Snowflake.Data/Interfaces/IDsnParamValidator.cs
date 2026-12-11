using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Interfaces;

/// <summary>Rejects a <typeparamref name="T"/> value of a parameter.</summary>
/// <typeparam name="T">The type the parameter's parser produces.</typeparam>
/// <remarks>Implementations are stateless and never throw.</remarks>
internal interface IDsnParamValidator<in T>
{
    /// <summary>Checks <paramref name="read"/>, the value after the parameter's read handlers.</summary>
    /// <param name="context">The parameter being read; <see cref="DsnParamContext.RawValue"/> is <see langword="null"/>.</param>
    /// <param name="store">The parameters being read, for a validator that compares with another parameter.</param>
    /// <param name="read">The value read, after the parameter's read handlers.</param>
    /// <param name="error">
    /// When the value is rejected, the failure to report, carrying the error code kept for backward compatibility; otherwise
    /// <see langword="null"/>.
    /// </param>
    /// <returns><see langword="true"/> when the value is accepted.</returns>
    bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, T read, [NotNullWhen(false)] out SnowflakeDriverException? error);

    /// <summary>Checks a parameter that is absent or empty and has no default.</summary>
    /// <param name="context">The parameter being read; <see cref="DsnParamContext.RawValue"/> is <see langword="null"/>.</param>
    /// <param name="store">The parameters being read.</param>
    /// <param name="error">
    /// When the parameter must be set, the failure to report; otherwise left unchanged.
    /// </param>
    /// <returns><see langword="true"/> when the parameter may be left unset.</returns>
    /// <remarks>
    /// Not called when the parameter has a value, or when reading its value already reported a failure.
    /// </remarks>
    bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error);
}
