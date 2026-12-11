using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Reads AUTHENTICATION_TIMEOUT from BROWSER_RESPONSE_TIMEOUT or LOGIN_TIMEOUT, depending on the authenticator, in
/// whole seconds.
/// </summary>
/// <remarks>
/// For backward compatibility, the old driver bounded the external browser and OAuth authorization code flows by
/// BROWSER_RESPONSE_TIMEOUT, and the Okta and OAuth client credentials flows by the login timeout only. An
/// AUTHENTICATION_TIMEOUT the caller set is used as given. Other authenticators read the value of the default, which
/// sf_core does not use for them. sf_core reads zero as no time at all, so a login timeout with no limit reads as
/// <see cref="int.MaxValue"/> seconds.
/// </remarks>
internal sealed class AuthenticationTimeoutForAuthenticator : IDsnParamReadHandler<TimeSpan>
{
    private AuthenticationTimeoutForAuthenticator()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static AuthenticationTimeoutForAuthenticator Instance { get; } = new();

    public TimeSpan OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read)
    {
        if (store.TryGetValue(context.ParamName, out var raw) && raw.Length != 0)
            return WholeSeconds(read);

        var authenticator = store.TryReadNamed<string>(DsnParamsRegistry.AuthenticatorName, out var name) ? name.Trim() : string.Empty;
        if (authenticator.Equals(Authenticators.ExternalBrowser, StringComparison.OrdinalIgnoreCase)
            || authenticator.Equals(Authenticators.OAuthAuthorizationCode, StringComparison.OrdinalIgnoreCase))
            return store.TryReadNamed<int>(DsnParamsRegistry.BrowserResponseTimeoutName, out var browser)
                ? TimeSpan.FromSeconds(browser)
                : read;

        if (authenticator.Equals(Authenticators.OAuthClientCredentials, StringComparison.OrdinalIgnoreCase)
            || authenticator.StartsWith(Authenticators.IdentityProviderUrlPrefix, StringComparison.OrdinalIgnoreCase))
        {
            if (!store.TryReadNamed<TimeSpan>(DsnParamsRegistry.LoginTimeoutName, out var login))
                return read;

            return login == Timeout.InfiniteTimeSpan || login == TimeSpan.Zero ? TimeSpan.FromSeconds(int.MaxValue) : login;
        }

        return read;
    }

    private static TimeSpan WholeSeconds(TimeSpan read) =>
        read == Timeout.InfiniteTimeSpan || read == TimeSpan.Zero
            ? TimeSpan.FromSeconds(int.MaxValue)
            : TimeSpan.FromSeconds(Math.Ceiling(read.TotalSeconds));
}
