using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Writes the certificate revocation check mode trimmed and in upper case, and reads <c>NATIVE</c> as <c>ENABLED</c>.</summary>
/// <remarks>
/// For backward compatibility, the old driver matched the mode without regard to case, and sf_core matches the upper case
/// spelling only. The old driver's <c>NATIVE</c> mode checked revocation through the operating system, which sf_core
/// cannot do, so it checks the certificate revocation lists, as <c>ENABLED</c> does, and logs a warning.
/// </remarks>
internal sealed class NormalizeCertRevocationMode : IDsnParamWriteHandler
{
    private const string Native = "NATIVE";
    private const string Enabled = "ENABLED";

    private NormalizeCertRevocationMode()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static NormalizeCertRevocationMode Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(context.ParamName, out var value))
            return;

        var normalized = value.Trim().ToUpperInvariant();
        if (normalized == Native)
        {
            context.Logger.CertRevocationNativeUsesEnabled(context.ParamName);
            normalized = Enabled;
        }

        if (normalized != value)
            store.SetValue(context.ParamName, normalized);
    }
}
