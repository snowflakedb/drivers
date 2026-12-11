using System.Collections;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.InteropServices;
using Snowflake.Data.Configuration;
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
    /// <summary>The account identifier.</summary>
    /// <remarks>
    /// An identifier that names a region, such as <c>myaccount.us-east-1</c>, is cut at its first <c>.</c>; see
    /// <see cref="SplitAccountRegion"/>.
    /// </remarks>
    internal static readonly DsnParam<string> Account = new(
        Name: "ACCOUNT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [SplitAccountRegion.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The host name of the Snowflake service.</summary>
    /// <remarks>An empty value counts as not set, so sf_core builds the host from the account.</remarks>
    internal static readonly DsnParam<string> Host = new(
        Name: "HOST",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether underscores in a host built from the account are kept rather than replaced by <c>-</c>.</summary>
    /// <remarks>
    /// sf_core resolves the name to its <c>preserve_underscores_in_hostname</c>. A value other than <c>true</c> or
    /// <c>false</c> is dropped with a warning, so underscores are replaced.
    /// </remarks>
    internal static readonly DsnParam<string> AllowUnderscoresInHost = new(
        Name: "ALLOWUNDERSCORESINHOST",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The scheme of the Snowflake service URL.</summary>
    /// <remarks>sf_core resolves the name to its <c>protocol</c>. A value other than <c>https</c> logs a warning.</remarks>
    internal static readonly DsnParam<string> Scheme = new(
        Name: "SCHEME",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [WarnInsecureScheme.Instance],
        Validators: [],
        Default: null);

    /// <summary>The secondary roles activated at login.</summary>
    /// <remarks>For backward compatibility, the value is upper-cased.</remarks>
    internal static readonly DsnParam<string> SecondaryRoles = new(
        Name: "SECONDARY_ROLES",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [UpperCaseValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The application name reported to Snowflake.</summary>
    /// <remarks>
    /// For backward compatibility, the default is the name of the running process; sf_core would otherwise report the
    /// driver name. An empty value also uses the default.
    /// </remarks>
    internal static readonly DsnParam<string> Application = new(
        Name: "APPLICATION",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [ApplicationName.Instance],
        Default: DriverMetadata.ProcessName);

    /// <summary>Whether the server checks at login that the database, schema and warehouse exist.</summary>
    /// <remarks>
    /// For backward compatibility, the default is <c>true</c>; sf_core sends nothing when it is not set. A value other
    /// than <c>true</c> or <c>false</c> is dropped with a warning, so the default is sent.
    /// </remarks>
    internal static readonly DsnParam<string> ValidateDefaultParameters = new(
        Name: "VALIDATE_DEFAULT_PARAMETERS",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: "true");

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
    /// sf_core resolves the name to its <c>private_key_password</c>. The parameter is declared so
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
    /// Left unset, sf_core selects key-pair authentication when a private key is set and password authentication
    /// otherwise. sf_core checks the value itself.
    /// </remarks>
    internal static readonly DsnParam<string> Authenticator = new(
        Name: "AUTHENTICATOR",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [new OAuthPoolingNeedsUser()],
        Default: null);

    /// <summary>The private key for key-pair authentication.</summary>
    /// <remarks>The key is dropped when <see cref="PrivateKeyFile"/> is also set.</remarks>
    internal static readonly DsnParam<string> PrivateKey = new(
        Name: "PRIVATE_KEY",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [PreferPrivateKeyFile.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The path of the private key file for key-pair authentication.</summary>
    /// <remarks>When <see cref="PrivateKey"/> is also set, the key is read from the file.</remarks>
    internal static readonly DsnParam<string> PrivateKeyFile = new(
        Name: "PRIVATE_KEY_FILE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [PreferPrivateKeyFile.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The login name.</summary>
    /// <remarks>
    /// The value is forwarded unchanged; it is declared so <see cref="OAuthPoolingNeedsUser"/> looks it up through the
    /// table. sf_core requires it for the authenticators that need it.
    /// </remarks>
    internal static readonly DsnParam<string> User = new(
        Name: "USER",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>Whether ID, OAuth and MFA tokens are kept in the operating system's credential store.</summary>
    /// <remarks>
    /// For backward compatibility, the default is <c>true</c> on Windows and <c>false</c> elsewhere. A value other than
    /// <c>true</c> or <c>false</c> is dropped with a warning, so the default is sent.
    /// </remarks>
    internal static readonly DsnParam<string> ClientStoreTemporaryCredential = new(
        Name: "CLIENT_STORE_TEMPORARY_CREDENTIAL",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false");

    /// <summary>
    /// Whether external browser login asks Snowflake for the identity provider's login URL rather than opening the
    /// Snowflake console login URL.
    /// </summary>
    /// <remarks>
    /// sf_core always asks for the identity provider's URL, so the parameter is not sent; <c>false</c> logs a warning.
    /// </remarks>
    internal static readonly DsnParam<string> DisableConsoleLogin = new(
        Name: "DISABLE_CONSOLE_LOGIN",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [WarnConsoleLoginNotSupported.Instance],
        Validators: [],
        Default: null);

    /// <summary>Whether OAuth authorization code login asks for single-use refresh tokens.</summary>
    /// <remarks>A value other than <c>true</c> or <c>false</c> is dropped with a warning, so sf_core applies its default.</remarks>
    internal static readonly DsnParam<string> OAuthEnableSingleUseRefreshTokens = new(
        Name: "OAUTHENABLESINGLEUSEREFRESHTOKENS",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The platform that attests the workload identity.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityProvider = new(
        Name: "WORKLOAD_IDENTITY_PROVIDER",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The AWS STS host the workload identity attestation is sent to.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityHost = new(
        Name: "WORKLOAD_IDENTITY_HOST",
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
        Validators: [Range<int>.AtLeast(1)],
        Default: 10);

    /// <summary>The minimum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MinPoolSize = new(
        Name: "MINPOOLSIZE",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.NonNegative, MinPoolSizeNotAboveMax.Instance, PasscodePoolingNeedsMfa.Instance],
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

    /// <summary>The bound on logging in, sent to sf_core as <c>login_timeout</c>.</summary>
    /// <remarks>
    /// The value read is the smallest that CONNECTION_TIMEOUT, RETRY_TIMEOUT and this parameter give when set; see
    /// <see cref="MinOfLoginTimeouts"/>. When none is set it is 300 seconds, the old driver's connection timeout, not
    /// sf_core's default.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> LoginTimeout = new(
        Name: "LOGIN_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [InfiniteUnlessPositive.Instance, MinOfLoginTimeouts.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(300));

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
        ReadHandlers: [new WarnDeprecated<TimeSpan>(LoginTimeout.Name), new AtLeast(TimeSpan.FromSeconds(300)), InfiniteUnlessPositive.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(300));

    /// <summary>How long a downloaded CRL stays valid, in seconds.</summary>
    /// <remarks>
    /// When unset or blank, the value sent comes from <c>SF_CRL_VALIDITY_TIME</c>, in days. A negative value is rejected as
    /// an invalid connection string.
    /// </remarks>
    internal static readonly DsnParam<long?> CrlValidityTime = new(
        Name: "CRL_VALIDITY_TIME",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, 36_500, EnvironmentFacade.Instance)],
        Validators: [Range<long>.Between(0, 36_500 * EnvironmentDaysInSeconds.SecondsPerDay)],
        Default: null);

    private static readonly EnvironmentDaysInSeconds CrlCacheRemovalDelayFromEnvironment =
        new(EnvVars.CrlCacheRemovalDelay, 36_500, EnvironmentFacade.Instance);

    /// <summary>How long an expired CRL stays in the disk cache, in seconds.</summary>
    /// <remarks>
    /// When unset or blank, the value sent comes from <c>SF_CRL_CACHE_REMOVAL_DELAY</c>, in days. A negative value is
    /// rejected as an invalid connection string. A value set here does not start sf_core's cache cleanup; see
    /// <see cref="CrlCacheStartCleanup"/>.
    /// </remarks>
    internal static readonly DsnParam<long?> CrlOnDiskCacheRemovalDelay = new(
        Name: "CRL_ON_DISK_CACHE_REMOVAL_DELAY",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [CrlCacheRemovalDelayFromEnvironment],
        Validators: [Range<long>.Between(0, 36_500 * EnvironmentDaysInSeconds.SecondsPerDay)],
        Default: null);

    /// <summary>Whether sf_core starts its CRL cache cleanup, which removes expired CRL files.</summary>
    /// <remarks>
    /// When unset or blank, the value sent is <c>true</c> if <c>SF_CRL_CACHE_REMOVAL_DELAY</c> supplies the removal delay,
    /// and nothing otherwise. The cleanup interval is not sent.
    /// </remarks>
    internal static readonly DsnParam<bool?> CrlCacheStartCleanup = new(
        Name: "CRL_CACHE_START_CLEANUP",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new StartCrlCleanupWithEnvironmentRemovalDelay(CrlCacheRemovalDelayFromEnvironment, CrlOnDiskCacheRemovalDelay.Name)],
        Validators: [],
        Default: null);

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
        Account,
        Host,
        AllowUnderscoresInHost,
        Scheme,
        SecondaryRoles,
        Application,
        ValidateDefaultParameters,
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
        PrivateKey,
        PrivateKeyFile,
        PrivateKeyPassword,
        User,
        ClientStoreTemporaryCredential,
        DisableConsoleLogin,
        OAuthEnableSingleUseRefreshTokens,
        WorkloadIdentityProvider,
        WorkloadIdentityHost,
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
        LoginTimeout,
        ConnectionTimeout,
        RetryTimeout,
        CrlValidityTime,
        CrlOnDiskCacheRemovalDelay,
        CrlCacheStartCleanup,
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
