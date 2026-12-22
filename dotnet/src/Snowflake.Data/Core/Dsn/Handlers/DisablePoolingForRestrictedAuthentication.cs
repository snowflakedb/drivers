using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Turns pooling off when the caller did not set it and the authentication method is one the pool does not handle well,
/// and warns when the caller turned pooling on for such a method.
/// </summary>
/// <remarks>
/// The methods are <c>externalbrowser</c>, <c>oauth_authorization_code</c>, <c>snowflake_jwt</c> with a private key
/// file and no private key password, and any authenticator with <c>token_file_path</c> set. In each the secret, and
/// for a token possibly the identity, comes from outside the connection string.
/// </remarks>
internal sealed class DisablePoolingForRestrictedAuthentication : IDsnParamReadHandler<bool>
{
    private DisablePoolingForRestrictedAuthentication()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static DisablePoolingForRestrictedAuthentication Instance { get; } = new();

    public bool OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, bool read)
    {
        var restricted = RestrictedAuthentication(store);
        if (restricted is null || !read)
            return read;

        if (!IsSet(store, DsnParamsRegistry.PoolingEnabledName))
        {
            context.Logger.PoolingDisabledForAuthentication(restricted);
            return false;
        }

        context.Logger.PoolingNotRecommendedForAuthentication(restricted);
        return true;
    }

    private static string? RestrictedAuthentication(IReadOnlyDsnParamStore store)
    {
        store.TryGetValue(DsnParamsRegistry.AuthenticatorName, out var authenticator);
        if (Authenticators.ExternalBrowser.Equals(authenticator, StringComparison.OrdinalIgnoreCase))
            return "external browser";

        if (Authenticators.SnowflakeJwt.Equals(authenticator, StringComparison.OrdinalIgnoreCase)
            && IsSet(store, DsnParamsRegistry.PrivateKeyFileName)
            && !IsSet(store, DsnParamsRegistry.PrivateKeyPasswordName))
            return "key pair with private key in a file";

        if (Authenticators.OAuthAuthorizationCode.Equals(authenticator, StringComparison.OrdinalIgnoreCase))
            return "oauth authorization code";

        return IsSet(store, DsnParamsRegistry.TokenFilePathName) ? "token in a file" : null;
    }

    private static bool IsSet(IReadOnlyDsnParamStore store, string name) =>
        store.TryGetValue(name, out var value) && !string.IsNullOrEmpty(value);
}
