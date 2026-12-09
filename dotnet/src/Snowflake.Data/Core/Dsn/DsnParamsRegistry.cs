using System.Collections;
using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>
/// The connection-string parameters the wrapper rewrites, reads, validates, or does not forward to sf_core.
/// </summary>
/// <remarks>
/// A key that has no entry is forwarded unchanged. sf_core matches it case-insensitively, and sends a key it does not
/// recognize to the server as a session parameter at login.
/// </remarks>
internal sealed class DsnParamsRegistry : IEnumerable<DsnParam>
{
    /// <summary>The database the session uses.</summary>
    internal static readonly DsnParam<string> Db = new(
        Name: "DB",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The schema the session uses.</summary>
    internal static readonly DsnParam<string> Schema = new(
        Name: "SCHEMA",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The warehouse the session uses.</summary>
    internal static readonly DsnParam<string> Warehouse = new(
        Name: "WAREHOUSE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The role the session uses.</summary>
    internal static readonly DsnParam<string> Role = new(
        Name: "ROLE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether the SAML postback URL check is skipped.</summary>
    internal static readonly DsnParam<string> DisableSamlUrlCheck = new(
        Name: "DISABLE_SAML_URL_CHECK",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether the MFA passcode is appended to the password.</summary>
    internal static readonly DsnParam<string> PasscodeInPassword = new(
        Name: "PASSCODEINPASSWORD",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether retried requests report why they were retried.</summary>
    internal static readonly DsnParam<string> IncludeRetryReason = new(
        Name: "INCLUDERETRYREASON",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether the query context cache is disabled.</summary>
    internal static readonly DsnParam<string> DisableQueryContextCache = new(
        Name: "DISABLEQUERYCONTEXTCACHE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether file transfers to GCS use a downscoped credential.</summary>
    internal static readonly DsnParam<string> GcsUseDownscopedCredential = new(
        Name: "GCS_USE_DOWNSCOPED_CREDENTIAL",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The password of an encrypted private key.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): the value is forwarded unchanged; it is declared so
    /// <see cref="DisablePoolingForRestrictedAuthentication"/> looks it up through the table.
    /// </remarks>
    internal static readonly DsnParam<string> PrivateKeyPassword = new(
        Name: "PRIVATE_KEY_PWD",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether the connection goes through the proxy the other proxy keys describe.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): read in the wrapper, which drops the other proxy keys unless it is true. sf_core does not
    /// resolve this key, and a key it does not resolve would reach the server as a login session parameter, so the value
    /// is dropped and the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> UseProxy = new(
        Name: "USEPROXY",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The host of the proxy.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): migrate to sf_core's <c>proxy_host</c>. sf_core does not resolve this key under this name yet,
    /// and a key it does not resolve would reach the server as a login session parameter, so the value is dropped and
    /// the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> ProxyHost = new(
        Name: "PROXYHOST",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The port of the proxy.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): migrate to sf_core's <c>proxy_port</c>. sf_core does not resolve this key under this name yet,
    /// and a key it does not resolve would reach the server as a login session parameter, so the value is dropped and
    /// the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> ProxyPort = new(
        Name: "PROXYPORT",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The user name for the proxy.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): migrate to sf_core's <c>proxy_user</c>. sf_core does not resolve this key under this name yet,
    /// and a key it does not resolve would reach the server as a login session parameter, so the value is dropped and
    /// the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> ProxyUser = new(
        Name: "PROXYUSER",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The password for the proxy.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): migrate to sf_core's <c>proxy_password</c>. sf_core does not resolve this key under this name yet,
    /// and a key it does not resolve would reach the server as a login session parameter, so the value is dropped and
    /// the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> ProxyPassword = new(
        Name: "PROXYPASSWORD",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The hosts the connection reaches without the proxy.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): migrate to sf_core's <c>no_proxy</c>. sf_core does not resolve this key under this name yet,
    /// and a key it does not resolve would reach the server as a login session parameter, so the value is dropped and
    /// the connection does not use a proxy.
    /// </remarks>
    internal static readonly DsnParam<string> NonProxyHosts = new(
        Name: "NONPROXYHOSTS",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>How the session authenticates.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): the value is forwarded unchanged; it is declared for the pooling rules that depend on it.
    /// </remarks>
    internal static readonly DsnParam<string> Authenticator = new(
        Name: "AUTHENTICATOR",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [new OAuthPoolingNeedsUser()],
        Default: null);

    /// <summary>The path of the private key file for key-pair authentication.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): the value is forwarded unchanged; it is declared so
    /// <see cref="DisablePoolingForRestrictedAuthentication"/> looks it up through the table.
    /// </remarks>
    internal static readonly DsnParam<string> PrivateKeyFile = new(
        Name: "PRIVATE_KEY_FILE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The login name.</summary>
    /// <remarks>
    /// TODO(SNOW-4534213): the value is forwarded unchanged; it is declared so <see cref="OAuthPoolingNeedsUser"/> looks
    /// it up through the table.
    /// </remarks>
    internal static readonly DsnParam<string> User = new(
        Name: "USER",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The maximum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MaxPoolSize = new(
        Name: "MAXPOOLSIZE",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [IntRange.Positive],
        Default: 10);

    /// <summary>The minimum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MinPoolSize = new(
        Name: "MINPOOLSIZE",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [IntRange.NonNegative, MinPoolSizeNotAboveMax.Instance],
        Default: 2);

    /// <summary>How a pooled session is treated after its session context changes.</summary>
    internal static readonly DsnParam<ChangedSessionBehavior> ChangedSession = new(
        Name: "CHANGEDSESSION",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: ChangedSessionBehavior.Destroy);

    /// <summary>How long a request waits for an idle pooled session.</summary>
    internal static readonly DsnParam<TimeSpan> WaitingForIdleSessionTimeout = new(
        Name: "WAITINGFORIDLESESSIONTIMEOUT",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [FiniteTimeout.Instance],
        Default: TimeSpan.FromSeconds(30));

    /// <summary>How long a session may stay in a pool partition.</summary>
    internal static readonly DsnParam<TimeSpan> ExpirationTimeout = new(
        Name: "EXPIRATIONTIMEOUT",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: TimeSpan.FromHours(1));

    /// <summary>Whether a pool partition pools sessions.</summary>
    internal static readonly DsnParam<bool> PoolingEnabled = new(
        Name: "POOLINGENABLED",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [DisablePoolingForRestrictedAuthentication.Instance],
        Validators: [],
        Default: true);

    /// <summary>How long opening a session may take.</summary>
    /// <remarks>
    /// The value read is at most <see cref="RetryTimeout"/>. sf_core has no parameter of this name today, so forwarding
    /// it would send it to the server as a login session parameter.
    /// TODO(SNOW-4534213): the pool reports the value, but it does not bound opening a session yet; a later pull request in
    /// this stack applies it.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> ConnectionTimeout = new(
        Name: "CONNECTION_TIMEOUT",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [InfiniteUnlessPositive.Instance, NotAboveRetryTimeout.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(300));

    /// <summary>The bound on retrying the login request.</summary>
    /// <remarks>
    /// A positive value below 300 seconds is read as 300 seconds. sf_core's <c>retry_timeout</c> bounds a single request
    /// rather than the login retries, so the value is not forwarded to it.
    /// TODO(SNOW-4534213): the value does not bound the login retries yet; a later pull request in
    /// this stack applies it.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> RetryTimeout = new(
        Name: "RETRY_TIMEOUT",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [new AtLeast(TimeSpan.FromSeconds(300)), InfiniteUnlessPositive.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(300));

    private readonly List<DsnParam> _params;
    private readonly Dictionary<string, DsnParam> _byName;

    /// <summary>Creates a table of <paramref name="parameters"/>, in the order given.</summary>
    /// <exception cref="ArgumentException">Thrown when two parameters have the same name, ignoring case.</exception>
    internal DsnParamsRegistry(IEnumerable<DsnParam> parameters)
    {
        _params = [.. parameters];
        _byName = _params.ToDictionary(param => param.Name, param => param, StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>The parameters of the dotnet driver.</summary>
    internal static DsnParamsRegistry Instance { get; } = new(
    [
        Db,
        Schema,
        Warehouse,
        Role,
        DisableSamlUrlCheck,
        PasscodeInPassword,
        IncludeRetryReason,
        DisableQueryContextCache,
        GcsUseDownscopedCredential,
        Authenticator,
        PrivateKeyFile,
        PrivateKeyPassword,
        User,
        UseProxy,
        ProxyHost,
        ProxyPort,
        ProxyUser,
        ProxyPassword,
        NonProxyHosts,
        MaxPoolSize,
        MinPoolSize,
        ChangedSession,
        WaitingForIdleSessionTimeout,
        ExpirationTimeout,
        PoolingEnabled,
        ConnectionTimeout,
        RetryTimeout,
    ]);

    /// <summary>Returns the parameters, in the order they were given.</summary>
    public IEnumerator<DsnParam> GetEnumerator() => _params.GetEnumerator();

    /// <inheritdoc />
    IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

    /// <summary>Gets the parameter named <paramref name="name"/>, ignoring case.</summary>
    /// <returns><see langword="true"/> when the table has the parameter.</returns>
    internal bool TryGet(string name, [NotNullWhen(true)] out DsnParam? param) => _byName.TryGetValue(name, out param);

    /// <summary>Passes every parameter, in the order it was given, to <paramref name="visitor"/>.</summary>
    internal void Accept(IDsnParamVisitor visitor)
    {
        foreach (var param in _params)
            param.Accept(visitor);
    }
}
