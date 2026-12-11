using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Turns pooling off when the caller did not set it and the authentication method is one the pool does not handle well,
/// and warns when the caller turned pooling on for such a method.
/// </summary>
/// <remarks>
/// The methods are <c>externalbrowser</c>, <c>oauth_authorization_code</c>, and <c>snowflake_jwt</c> with a private key
/// file and no private key password.
/// </remarks>
internal sealed class DisablePoolingForRestrictedAuthentication : IDsnParamReadHandler<bool>
{
    private const string ExternalBrowserAuthenticator = "externalbrowser";
    private const string KeyPairAuthenticator = "snowflake_jwt";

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

        if (!IsSet(store, DsnParamsRegistry.PoolingEnabled.Name))
        {
            context.Logger.PoolingDisabledForAuthentication(restricted);
            return false;
        }

        context.Logger.PoolingNotRecommendedForAuthentication(restricted);
        return true;
    }

    private static string? RestrictedAuthentication(IReadOnlyDsnParamStore store)
    {
        store.TryGetValue(DsnParamsRegistry.Authenticator.Name, out var authenticator);
        if (ExternalBrowserAuthenticator.Equals(authenticator, StringComparison.OrdinalIgnoreCase))
            return "external browser";

        if (KeyPairAuthenticator.Equals(authenticator, StringComparison.OrdinalIgnoreCase)
            && IsSet(store, DsnParamsRegistry.PrivateKeyFile.Name)
            && !IsSet(store, DsnParamsRegistry.PrivateKeyPassword.Name))
            return "key pair with private key in a file";

        return OAuthPoolingNeedsUser.Authenticator.Equals(authenticator, StringComparison.OrdinalIgnoreCase)
            ? "oauth authorization code"
            : null;
    }

    private static bool IsSet(IReadOnlyDsnParamStore store, string name) =>
        store.TryGetValue(name, out var value) && !string.IsNullOrEmpty(value);
}
