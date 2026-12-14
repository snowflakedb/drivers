using System.Collections;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.InteropServices;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Errors;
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
    /// <summary>The name of the <see cref="ConnectionTimeout"/> parameter.</summary>
    internal const string ConnectionTimeoutName = "CONNECTION_TIMEOUT";

    /// <summary>The name of the <see cref="RetryTimeout"/> parameter.</summary>
    internal const string RetryTimeoutName = "RETRY_TIMEOUT";

    /// <summary>The name of the <see cref="DisableRetry"/> parameter.</summary>
    internal const string DisableRetryName = "DISABLERETRY";

    /// <summary>The name of the <see cref="MaxHttpRetries"/> parameter.</summary>
    internal const string MaxHttpRetriesName = "MAXHTTPRETRIES";

    /// <summary>The name of the <see cref="ForceRetryOn404"/> parameter.</summary>
    internal const string ForceRetryOn404Name = "FORCERETRYON404";

    /// <summary>The name of the <see cref="RetryExtraStatusCodes"/> parameter.</summary>
    internal const string RetryExtraStatusCodesName = "RETRY_EXTRA_STATUS_CODES";

    /// <summary>The name of the <see cref="Ssl"/> parameter.</summary>
    internal const string SslName = "SSL";

    /// <summary>The name of the <see cref="PrivateKeyFile"/> parameter.</summary>
    internal const string PrivateKeyFileName = "PRIVATE_KEY_FILE";

    /// <summary>The name of the <see cref="PrivateKey"/> parameter.</summary>
    internal const string PrivateKeyName = "PRIVATE_KEY";

    /// <summary>The name of the <see cref="PrivateKeyPassword"/> parameter.</summary>
    internal const string PrivateKeyPasswordName = "PRIVATE_KEY_PWD";

    /// <summary>The name of the <see cref="PoolingEnabled"/> parameter.</summary>
    internal const string PoolingEnabledName = "POOLINGENABLED";

    /// <summary>The name of the <see cref="Authenticator"/> parameter.</summary>
    internal const string AuthenticatorName = "AUTHENTICATOR";

    /// <summary>The name of the <see cref="User"/> parameter.</summary>
    internal const string UserName = "USER";

    /// <summary>The name of the <see cref="WorkloadIdentityProvider"/> parameter.</summary>
    internal const string WorkloadIdentityProviderName = "WORKLOAD_IDENTITY_PROVIDER";

    /// <summary>The name of the <see cref="MaxPoolSize"/> parameter.</summary>
    internal const string MaxPoolSizeName = "MAXPOOLSIZE";

    /// <summary>The name of the <see cref="MinPoolSize"/> parameter.</summary>
    internal const string MinPoolSizeName = "MINPOOLSIZE";

    /// <summary>The name of the <see cref="BrowserResponseTimeout"/> parameter.</summary>
    internal const string BrowserResponseTimeoutName = "BROWSER_RESPONSE_TIMEOUT";

    /// <summary>The name of the <see cref="LoginTimeout"/> parameter.</summary>
    internal const string LoginTimeoutName = "LOGIN_TIMEOUT";

    /// <summary>The name of the <see cref="Application"/> parameter.</summary>
    internal const string ApplicationParamName = "APPLICATION";

    /// <summary>The name of the <see cref="WaitingForIdleSessionTimeout"/> parameter.</summary>
    internal const string WaitingForIdleSessionTimeoutName = "WAITINGFORIDLESESSIONTIMEOUT";

    /// <summary>The name of the <see cref="ChangedSession"/> parameter.</summary>
    internal const string ChangedSessionName = "CHANGEDSESSION";

    /// <summary>The name of the <see cref="ExpirationTimeout"/> parameter.</summary>
    internal const string ExpirationTimeoutName = "EXPIRATIONTIMEOUT";

    /// <summary>The account identifier.</summary>
    /// <remarks>
    /// Sent as written. sf_core requires it, checks its characters, and builds the host from it; an identifier that names
    /// a region, such as <c>myaccount.us-east-1</c>, keeps the region in the host.
    /// </remarks>
    internal static readonly DsnParam<string> Account = new(
        Name: "ACCOUNT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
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

    /// <summary>The protocol of the Snowflake service URL, sent as written.</summary>
    /// <remarks>A value other than <c>https</c> logs a warning, as for <see cref="Scheme"/>.</remarks>
    internal static readonly DsnParam<string> Protocol = new(
        Name: "PROTOCOL",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [WarnInsecureScheme.Instance],
        Validators: [],
        Default: null);

    /// <summary>Whether the connection uses TLS, sent as written. sf_core reads it in preference to the scheme.</summary>
    /// <remarks><c>false</c> logs a warning, as a plain http scheme does.</remarks>
    internal static readonly DsnParam<string> Ssl = new(
        Name: SslName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [WarnSslDisabled.Instance],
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
        Name: ApplicationParamName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [new ApplicationName(DriverMetadata.ProcessName)],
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
        Name: PrivateKeyPasswordName,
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
        Name: AuthenticatorName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [OAuthPoolingNeedsUser.Instance],
        Default: null);

    /// <summary>The private key for key-pair authentication.</summary>
    /// <remarks>The key is dropped when <see cref="PrivateKeyFile"/> is also set.</remarks>
    internal static readonly DsnParam<string> PrivateKey = new(
        Name: PrivateKeyName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [PreferPrivateKeyFile.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The path of the private key file for key-pair authentication.</summary>
    /// <remarks>When <see cref="PrivateKey"/> is also set, the key is read from the file.</remarks>
    internal static readonly DsnParam<string> PrivateKeyFile = new(
        Name: PrivateKeyFileName,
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
        Name: UserName,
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
        Name: WorkloadIdentityProviderName,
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
        Name: MaxPoolSizeName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.AtLeast(1)],
        Default: 10);

    /// <summary>The minimum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MinPoolSize = new(
        Name: MinPoolSizeName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.NonNegative, MinPoolSizeNotAboveMax.Instance, PasscodePoolingNeedsMfa.Instance],
        Default: 2);

    /// <summary>How a pooled session is treated after its session context changes.</summary>
    internal static readonly DsnParam<ChangedSessionBehavior> ChangedSession = new(
        Name: ChangedSessionName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: ChangedSessionBehavior.Destroy);

    /// <summary>How long a request waits for an idle pooled session.</summary>
    internal static readonly DsnParam<TimeSpan> WaitingForIdleSessionTimeout = new(
        Name: WaitingForIdleSessionTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [FiniteTimeout.Instance],
        Default: TimeSpan.FromSeconds(30));

    /// <summary>How long a session may stay in a pool partition.</summary>
    internal static readonly DsnParam<TimeSpan> ExpirationTimeout = new(
        Name: ExpirationTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: TimeSpan.FromHours(1));

    /// <summary>Whether a pool partition pools sessions.</summary>
    internal static readonly DsnParam<bool> PoolingEnabled = new(
        Name: PoolingEnabledName,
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
        Name: LoginTimeoutName,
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
        Name: ConnectionTimeoutName,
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
        Name: RetryTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [new WarnDeprecated<TimeSpan>(LoginTimeout.Name), new AtLeast(TimeSpan.FromSeconds(300)), InfiniteUnlessPositive.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(300));

    /// <summary>The number of retries after the first attempt of an HTTP request, as the old driver counted them.</summary>
    /// <remarks>
    /// The value is read as at least 7 when it is positive; see <see cref="ClampMaxHttpRetries"/>. Zero and negative
    /// values mean no limit. It is not sent; <see cref="RetryMaxAttempts"/> is read from it.
    /// </remarks>
    internal static readonly DsnParam<int> MaxHttpRetries = new(
        Name: MaxHttpRetriesName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [ClampMaxHttpRetries.Instance],
        Validators: [],
        Default: ClampMaxHttpRetries.MinimumRetries);

    /// <summary>Whether a failed HTTP request is not retried.</summary>
    /// <remarks>
    /// <c>true</c> reads <see cref="RetryMaxAttempts"/> as 1. The old driver still retried requests that failed without
    /// an HTTP response. It is not sent.
    /// </remarks>
    internal static readonly DsnParam<bool> DisableRetry = new(
        Name: DisableRetryName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: false);

    /// <summary>Whether a request that gets HTTP status 404 is retried.</summary>
    /// <remarks><c>true</c> adds 404 to <see cref="RetryExtraStatusCodes"/>; see <see cref="ForceRetryOn404"/>.</remarks>
    internal static readonly DsnParam<bool> ForceRetryOn404 = new(
        Name: ForceRetryOn404Name,
        Forwarding: DsnParamForwarding.Transposed,
        WriteHandlers: [Handlers.ForceRetryOn404.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: false);

    /// <summary>The HTTP status codes, besides the ones sf_core always retries, that make a request retry.</summary>
    internal static readonly DsnParam<string> RetryExtraStatusCodes = new(
        Name: RetryExtraStatusCodesName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [Handlers.ForceRetryOn404.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null);

    /// <summary>The number of attempts an HTTP request gets, the first included.</summary>
    /// <remarks>
    /// When the caller sets none of this, DISABLERETRY and MAXHTTPRETRIES, it is 8, the old driver's 7 retries after
    /// the first attempt, not sf_core's default; see <see cref="AttemptsFromLegacyRetryKeys"/>.
    /// </remarks>
    internal static readonly DsnParam<int> RetryMaxAttempts = new(
        Name: "RETRY_MAX_ATTEMPTS",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [AttemptsFromLegacyRetryKeys.Instance],
        Validators: [],
        Default: ClampMaxHttpRetries.MinimumRetries + 1);

    /// <summary>How many seconds the external browser and OAuth authorization code flows wait for the browser's response.</summary>
    /// <remarks>It is not sent; <see cref="AuthenticationTimeout"/> is read from it for those authenticators.</remarks>
    internal static readonly DsnParam<int> BrowserResponseTimeout = new(
        Name: BrowserResponseTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.NonNegative],
        Default: 120);

    /// <summary>The bound on the interactive part of logging in, sent to sf_core as <c>authentication_timeout</c>.</summary>
    /// <remarks>See <see cref="AuthenticationTimeoutForAuthenticator"/>.</remarks>
    internal static readonly DsnParam<TimeSpan> AuthenticationTimeout = new(
        Name: "AUTHENTICATION_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [AuthenticationTimeoutForAuthenticator.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(120));

    /// <summary>How long cancelling a query waits for the request that aborts it.</summary>
    /// <remarks>
    /// Zero returns at once, and the default, as for a negative value, waits until the request ends, as the old driver
    /// did.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> CleanupWait = new(
        Name: "CLEANUP_WAIT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [WholeSecondsKeepingInfinite.Instance],
        Validators: [],
        Default: Timeout.InfiniteTimeSpan);

    /// <summary>How long the request that aborts a cancelled query may take.</summary>
    /// <remarks>
    /// A negative value reads as 120 seconds, the bound the old driver left on the request, rather than as no bound.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> AbortRequestTimeout = new(
        Name: "ABORT_REQUEST_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new InfiniteUsesDefault(TimeSpan.FromSeconds(120))],
        Validators: [],
        Default: TimeSpan.FromSeconds(120));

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

    /// <summary>Inactivity timeout for result chunk downloads, in seconds. Unset means no timeout in this driver.</summary>
    /// <remarks>When unset or blank, the value sent comes from <c>SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT</c>, in seconds.</remarks>
    internal static readonly DsnParam<long?> ChunkDownloadReadTimeout = new(
        Name: "CHUNK_DOWNLOAD_READ_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new EnvironmentSeconds(EnvVars.ChunkDownloadIdleTimeout, EnvironmentFacade.Instance)],
        Validators: [],
        Default: null);

    /// <summary>
    /// Whether TIMESTAMP_LTZ values are read in the session's TIMEZONE instead of the machine's local time zone.
    /// </summary>
    internal static readonly DsnParam<bool> HonorSessionTimezone = new(
        Name: "HONORSESSIONTIMEZONE",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: false);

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
        Protocol,
        Ssl,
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
        MaxHttpRetries,
        DisableRetry,
        ForceRetryOn404,
        RetryExtraStatusCodes,
        RetryMaxAttempts,
        BrowserResponseTimeout,
        AuthenticationTimeout,
        CleanupWait,
        AbortRequestTimeout,
        CrlValidityTime,
        CrlOnDiskCacheRemovalDelay,
        CrlCacheStartCleanup,
        ChunkDownloadReadTimeout,
        HonorSessionTimezone,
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

    /// <summary>Gets the parameter named <paramref name="name"/> when it holds values of type <typeparamref name="T"/>.</summary>
    /// <returns>The parameter, or <see langword="null"/> when the table does not hold it.</returns>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when the parameter does not hold <typeparamref name="T"/> values.</exception>
    internal DsnParam<T>? Find<T>(string name)
    {
        if (!_byName.TryGetValue(name, out var param))
            return null;

        return param as DsnParam<T>
            ?? throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, $"Parameter {name} does not hold {typeof(T).Name} values.");
    }

    /// <summary>Gets the parameter named <paramref name="name"/>, which the caller expects the table to hold.</summary>
    /// <exception cref="SnowflakeDriverException"><see cref="SFError.INTERNAL_ERROR"/> when the table does not hold it.</exception>
    internal DsnParam<T> Get<T>(string name) => Find<T>(name)
        ?? throw new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, $"Parameter {name} is not in the table.");
}
