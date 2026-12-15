using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects a certificate revocation check mode other than <c>ENABLED</c>, <c>ADVISORY</c> and <c>DISABLED</c>, with
/// <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <remarks>
/// It reads the value after <see cref="Handlers.NormalizeCertRevocationMode"/>, which has turned <c>NATIVE</c> into
/// <c>ENABLED</c>.
/// </remarks>
internal sealed class CertRevocationMode : IDsnParamValidator<string>
{
    private CertRevocationMode()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static CertRevocationMode Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, string read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read is "ENABLED" or "ADVISORY" or "DISABLED"
            ? null
            : new SnowflakeDriverException(
                SFError.INVALID_CONNECTION_STRING,
                null,
                $"Parameter {context.ParamName} should have one of following values: ENABLED, ADVISORY, DISABLED, NATIVE.");
        return error is null;
    }
}
