using Google.Protobuf.Collections;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

/// <summary>The parameters of one connection string and the options a session opened with them sends to sf_core.</summary>
/// <remarks>
/// The parameters are resolved and validated once, when the instance is created, before any session handle exists.
/// sf_core's warnings about them are logged to <see cref="Logger"/>.
/// </remarks>
internal sealed class SessionOptions
{
    private const string ConnectionNameKey = "connection_name";

    private static readonly HashSet<string> s_interactiveAuthenticators = new(StringComparer.OrdinalIgnoreCase)
    {
        Authenticators.ExternalBrowser,
        Authenticators.OAuthAuthorizationCode,
        Authenticators.UsernamePasswordMfa,
    };

    private SessionOptions(IReadOnlyDsnParamStore parameters, MapField<string, ConfigSetting> coreOptions, bool noConnectionDetails)
    {
        Parameters = parameters;
        CoreOptions = coreOptions;
        NoConnectionDetails = noConnectionDetails;
    }

    /// <summary>The parameters as resolved and validated by the handler that loaded them.</summary>
    internal IReadOnlyDsnParamStore Parameters { get; }

    /// <summary>The options sent to sf_core.</summary>
    internal MapField<string, ConfigSetting> CoreOptions { get; }

    /// <summary>
    /// True when the connection string sets no key that is sent to sf_core, so sf_core reads the default connection
    /// profile.
    /// </summary>
    internal bool NoConnectionDetails { get; }

    /// <summary>
    /// True when sf_core reads part of the login identity from a file at every login: it merges a connection profile
    /// from its configuration files, because the connection string sets no key that is sent to sf_core or names a
    /// profile with <c>connection_name</c>, or it reads the token from the file that <c>token_file_path</c> names.
    /// </summary>
    /// <remarks>
    /// The file's contents never reach the wrapper and can change between logins, so the connection string does not
    /// identify the session that such options open.
    /// </remarks>
    internal bool ReadsIdentityFromFile =>
        NoConnectionDetails
        || Parameters.TryGetValue(ConnectionNameKey, out _)
        || (Parameters.TryGetValue(DsnParamsRegistry.TokenFilePathName, out var tokenFile) && tokenFile.Length > 0);

    /// <summary>
    /// True when a login with these options can need the user: the authenticator is <c>externalbrowser</c> or
    /// <c>oauth_authorization_code</c>, which open a browser, or <c>username_password_mfa</c>, which sends an MFA push
    /// or uses a one-time passcode.
    /// </summary>
    /// <remarks>
    /// A background login has no caller to answer a prompt, and the pool cannot tell beforehand whether a cached token
    /// will answer it. Without a valid cached token, which includes <c>client_store_temporary_credential=false</c>, such
    /// a login opens a browser, sends an MFA push, or replays a passcode.
    /// </remarks>
    internal bool LoginMayNeedUser =>
        Parameters.TryGetValue(DsnParamsRegistry.AuthenticatorName, out var authenticator)
        && s_interactiveAuthenticators.Contains(authenticator.Trim());

    /// <summary>The logger the parameters were loaded with.</summary>
    internal ILogger Logger => Parameters.Logger;

    /// <summary>Loads <paramref name="connectionString"/> with <paramref name="handler"/> and resolves its options.</summary>
    /// <exception cref="SnowflakeDriverException">The connection string is malformed or a parameter is invalid.</exception>
    internal static SessionOptions Load(IDsnHandler handler, string connectionString, ILogger logger)
    {
        var store = new DsnParamStore(logger);
        handler.Load(connectionString, store);
        var resolved = handler.Resolve(store);
        return new SessionOptions(resolved, handler.ToCoreOptions(resolved), !store.HasConnectionDetails());
    }
}
