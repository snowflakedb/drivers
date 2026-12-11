using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects pooling that is explicitly enabled for the <c>oauth_authorization_code</c> authenticator when the connection
/// string has no user, with <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <remarks>
/// The rule involves <see cref="DsnParamsRegistry.PoolingEnabled"/>, <see cref="DsnParamsRegistry.Authenticator"/> and
/// <see cref="DsnParamsRegistry.User"/>. It is declared on <see cref="DsnParamsRegistry.Authenticator"/>, which is set whenever the rule
/// is broken; <see cref="DsnParamsRegistry.User"/> cannot carry it because a validator does not run for a parameter that is not
/// set. Pooling is read with its read handlers, so it counts as enabled only when the caller sets it to
/// <see langword="true"/>: left unset, <see cref="Handlers.DisablePoolingForRestrictedAuthentication"/> turns it off for
/// this authenticator.
/// </remarks>
internal sealed class OAuthPoolingNeedsUser : IDsnParamValidator<string>
{
    /// <summary>The authenticator the rule applies to.</summary>
    internal const string Authenticator = "oauth_authorization_code";

    private const string Message =
        "You cannot enable pooling for oauth authorization code authentication without specifying a user in the connection string.";

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, string read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = null;

        if (!Authenticator.Equals(read, StringComparison.OrdinalIgnoreCase))
            return true;

        if (!store.TryReadValue(DsnParamsRegistry.PoolingEnabled, out var enabled, []) || !enabled)
            return true;

        if (store.TryGetValue(DsnParamsRegistry.User.Name, out var user) && !string.IsNullOrEmpty(user))
            return true;

        error = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, Message);

        return false;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
}
