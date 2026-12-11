using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects a passcode, or <c>passcodeInPassword=true</c>, while pooling is enabled with a positive minimum pool size and the
/// authenticator is not <c>username_password_mfa</c>, with <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <remarks>
/// The rule is declared on <see cref="DsnParamsRegistry.MinPoolSize"/>, which has a default, so it runs for every connection
/// string. Pooling is read with its read handlers, as the partition reads it.
/// </remarks>
internal sealed class PasscodePoolingNeedsMfa : IDsnParamValidator<int>
{
    private const string Message =
        "Passcode with MinPoolSize feature of connection pool allowed only for username_password_mfa authentication";

    private const string MfaAuthenticator = "username_password_mfa";
    private const string PasscodeKey = "PASSCODE";

    private PasscodePoolingNeedsMfa()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static PasscodePoolingNeedsMfa Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, int read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read > 0 && UsesPasscode(store) && !IsMfaAuthenticator(store) && IsPoolingEnabled(store)
            ? new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, Message)
            : null;
        return error is null;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;

    private static bool UsesPasscode(IReadOnlyDsnParamStore store)
    {
        if (store.TryGetValue(PasscodeKey, out var passcode) && !string.IsNullOrEmpty(passcode))
            return true;

        return store.TryGetValue(DsnParamsRegistry.PasscodeInPassword.Name, out var inPassword)
            && DsnParser.Instance.TryParse<bool>(inPassword, out var enabled)
            && enabled;
    }

    private static bool IsMfaAuthenticator(IReadOnlyDsnParamStore store) =>
        store.TryGetValue(DsnParamsRegistry.Authenticator.Name, out var authenticator)
        && MfaAuthenticator.Equals(authenticator, StringComparison.OrdinalIgnoreCase);

    private static bool IsPoolingEnabled(IReadOnlyDsnParamStore store) =>
        store.TryReadValue(DsnParamsRegistry.PoolingEnabled, out var enabled, []) && enabled;
}
