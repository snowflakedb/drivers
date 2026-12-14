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
/// The connection-string parameters the wrapper accepts, and how each is rewritten, read, validated and forwarded to
/// sf_core.
/// </summary>
/// <remarks>
/// Only a <see cref="DsnParamForwarding.Forwarded"/> parameter is sent to sf_core, under its name; a key that has no
/// entry is not sent, and a warning names it. sf_core sends a key it does not recognize to the server as a session
/// parameter at login, so a session parameter the driver supports in the connection string has an entry here too.
/// </remarks>
internal sealed class DsnParamsRegistry : IEnumerable<DsnParam>
{
    /// <summary>The name of the <see cref="ConnectionTimeout"/> parameter.</summary>
    internal const string ConnectionTimeoutName = "CONNECTION_TIMEOUT";

    /// <summary>The name of the <see cref="RetryTimeout"/> parameter.</summary>
    internal const string RetryTimeoutName = "RETRY_TIMEOUT";

    /// <summary>The name of the <see cref="UseProxy"/> parameter.</summary>
    internal const string UseProxyName = "USEPROXY";

    /// <summary>The name of the <see cref="ProxyHost"/> parameter.</summary>
    internal const string ProxyHostName = "PROXYHOST";

    /// <summary>The name of the <see cref="ProxyPort"/> parameter.</summary>
    internal const string ProxyPortName = "PROXYPORT";

    /// <summary>The name of the <see cref="ProxyUser"/> parameter.</summary>
    internal const string ProxyUserName = "PROXYUSER";

    /// <summary>The name of the <see cref="ProxyPassword"/> parameter.</summary>
    internal const string ProxyPasswordName = "PROXYPASSWORD";

    /// <summary>The name of the <see cref="NonProxyHosts"/> parameter.</summary>
    internal const string NonProxyHostsName = "NONPROXYHOSTS";

    /// <summary>The name of the <see cref="NoProxy"/> parameter.</summary>
    internal const string NoProxyName = "NO_PROXY";

    /// <summary>The name of the <see cref="UseProxyEnv"/> parameter.</summary>
    internal const string UseProxyEnvName = "USE_PROXY_ENV";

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
        Name: "ACCOUNT");

    /// <summary>The host name of the Snowflake service.</summary>
    /// <remarks>An empty value counts as not set, so sf_core builds the host from the account.</remarks>
    internal static readonly DsnParam<string> Host = new(
        Name: "HOST",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The port of the Snowflake service.</summary>
    internal static readonly DsnParam<string> Port = new(
        Name: "PORT");

    /// <summary>The <c>connections.toml</c> profile sf_core reads the connection from.</summary>
    internal static readonly DsnParam<string> ConnectionName = new(
        Name: "CONNECTION_NAME");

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
        Default: null,
        Aliases: ["preserve_underscores_in_hostname"]);

    /// <summary>The scheme of the Snowflake service URL.</summary>
    /// <remarks>sf_core resolves the name to its <c>protocol</c>. A value other than <c>https</c> logs a warning.</remarks>
    internal static readonly DsnParam<string> Scheme = new(
        Name: "SCHEME",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [WarnInsecureScheme.Instance],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The protocol of the Snowflake service URL, sent as written.</summary>
    /// <remarks>A value other than <c>https</c> logs a warning, as for <see cref="Scheme"/>.</remarks>
    internal static readonly DsnParam<string> Protocol = new(
        Name: "PROTOCOL",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [WarnInsecureScheme.Instance],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether the connection uses TLS, sent as written. sf_core reads it in preference to the scheme.</summary>
    /// <remarks><c>false</c> logs a warning, as a plain http scheme does.</remarks>
    internal static readonly DsnParam<string> Ssl = new(
        Name: SslName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [WarnSslDisabled.Instance],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The secondary roles activated at login.</summary>
    /// <remarks>For backward compatibility, the value is upper-cased.</remarks>
    internal static readonly DsnParam<string> SecondaryRoles = new(
        Name: "SECONDARY_ROLES",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [UpperCaseValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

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
        Default: DriverMetadata.ProcessName,
        Aliases: []);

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
        Default: "true",
        Aliases: []);

    /// <summary>The database the session uses.</summary>
    internal static readonly DsnParam<string> Db = new(
        Name: "DB",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: ["database"]);

    /// <summary>The schema the session uses.</summary>
    internal static readonly DsnParam<string> Schema = new(
        Name: "SCHEMA",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The warehouse the session uses.</summary>
    internal static readonly DsnParam<string> Warehouse = new(
        Name: "WAREHOUSE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The role the session uses.</summary>
    internal static readonly DsnParam<string> Role = new(
        Name: "ROLE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [QuotedObjectName.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether the SAML postback URL check is skipped.</summary>
    internal static readonly DsnParam<string> DisableSamlUrlCheck = new(
        Name: "DISABLE_SAML_URL_CHECK",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether the MFA passcode is appended to the password.</summary>
    internal static readonly DsnParam<string> PasscodeInPassword = new(
        Name: "PASSCODEINPASSWORD",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether retried requests report why they were retried.</summary>
    internal static readonly DsnParam<string> IncludeRetryReason = new(
        Name: "INCLUDERETRYREASON",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: ["include_retry_reason"]);

    /// <summary>Whether the query context cache is disabled.</summary>
    internal static readonly DsnParam<string> DisableQueryContextCache = new(
        Name: "DISABLEQUERYCONTEXTCACHE",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: ["disable_query_context_cache"]);

    /// <summary>Whether file transfers to GCS use a downscoped credential.</summary>
    internal static readonly DsnParam<string> GcsUseDownscopedCredential = new(
        Name: "GCS_USE_DOWNSCOPED_CREDENTIAL",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The query tag of the session.</summary>
    internal static readonly DsnParam<string> QueryTag = new(
        Name: "QUERY_TAG");

    /// <summary>The time zone of the session.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> Timezone = new(
        Name: "TIMEZONE");

    /// <summary>Whether the session is kept alive while the connection is idle.</summary>
    internal static readonly DsnParam<string> ClientSessionKeepAlive = new(
        Name: "CLIENT_SESSION_KEEP_ALIVE");

    /// <summary>How many seconds pass between the heartbeats that keep the session alive.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> ClientSessionKeepAliveHeartbeatFrequency = new(
        Name: "CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY");

    /// <summary>How many threads fetch result chunks.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> ClientPrefetchThreads = new(
        Name: "CLIENT_PREFETCH_THREADS");

    /// <summary>The result format the server sends query results in, <c>ARROW</c> or <c>JSON</c>.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> DotnetQueryResultFormat = new(
        Name: "DOTNET_QUERY_RESULT_FORMAT");

    /// <summary>Whether query text is logged.</summary>
    internal static readonly DsnParam<string> LogQueryText = new(
        Name: "LOG_QUERY_TEXT");

    /// <summary>Whether query parameters are logged.</summary>
    internal static readonly DsnParam<string> LogQueryParameters = new(
        Name: "LOG_QUERY_PARAMETERS");

    /// <summary>The longest query text that is logged.</summary>
    internal static readonly DsnParam<string> LogMaxQueryLength = new(
        Name: "LOG_MAX_QUERY_LENGTH");

    /// <summary>The password of an encrypted private key.</summary>
    /// <remarks>
    /// sf_core resolves the name to its <c>private_key_password</c>. The parameter is declared so
    /// <see cref="DisablePoolingForRestrictedAuthentication"/> looks it up through the table.
    /// </remarks>
    internal static readonly DsnParam<string> PrivateKeyPassword = new(
        Name: PrivateKeyPasswordName,
        Aliases: ["private_key_password"]);

    /// <summary>Whether the connection goes through the proxy the other proxy keys describe.</summary>
    /// <remarks>
    /// It is not sent. Unless it is <c>true</c> the other proxy keys read as empty, so they are not sent and the
    /// connection does not use a proxy. When it is <c>true</c>, PROXYHOST and PROXYPORT are required unless
    /// USE_PROXY_ENV is <c>true</c>, and PROXYPASSWORD is required when PROXYUSER is set; see
    /// <see cref="ProxyKeysRequired"/>.
    /// </remarks>
    internal static readonly DsnParam<bool> UseProxy = new(
        Name: UseProxyName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [ProxyKeysRequired.Instance],
        Default: false,
        Aliases: []);

    /// <summary>The host of the proxy.</summary>
    internal static readonly DsnParam<string> ProxyHost = new(
        Name: ProxyHostName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [ProxyOnlyWithUseProxy.Instance],
        Validators: [],
        Default: null,
        Aliases: ["proxy_host"]);

    /// <summary>The port of the proxy.</summary>
    internal static readonly DsnParam<string> ProxyPort = new(
        Name: ProxyPortName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [ProxyOnlyWithUseProxy.Instance],
        Validators: [],
        Default: null,
        Aliases: ["proxy_port"]);

    /// <summary>The user name for the proxy.</summary>
    internal static readonly DsnParam<string> ProxyUser = new(
        Name: ProxyUserName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [ProxyOnlyWithUseProxy.Instance],
        Validators: [],
        Default: null,
        Aliases: ["proxy_user"]);

    /// <summary>The password for the proxy.</summary>
    internal static readonly DsnParam<string> ProxyPassword = new(
        Name: ProxyPasswordName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [DropEmptyValue.Instance],
        ReadHandlers: [ProxyOnlyWithUseProxy.Instance],
        Validators: [],
        Default: null,
        Aliases: ["proxy_password"]);

    /// <summary>The hosts the connection reaches without the proxy, in the old driver's format.</summary>
    /// <remarks>It is not sent; <see cref="NoProxy"/> is read from it.</remarks>
    internal static readonly DsnParam<string> NonProxyHosts = new(
        Name: NonProxyHostsName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The hosts the connection reaches without the proxy, in sf_core's format.</summary>
    /// <remarks>
    /// When it is not set it is read from NONPROXYHOSTS; see <see cref="NoProxyFromNonProxyHosts"/>. The empty default
    /// lets that read run when neither is set, and nothing is sent when it reads an empty value.
    /// </remarks>
    internal static readonly DsnParam<string> NoProxy = new(
        Name: NoProxyName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [NoProxyFromNonProxyHosts.Instance],
        Validators: [],
        Default: string.Empty,
        Aliases: []);

    /// <summary>Whether the proxy is read from the HTTP_PROXY, HTTPS_PROXY and NO_PROXY environment variables.</summary>
    /// <remarks>
    /// It reads as empty unless USEPROXY is <c>true</c>, as the other proxy keys do. When it is not sent, sf_core does
    /// not read the environment for this driver. A proxy the other keys describe takes precedence.
    /// </remarks>
    internal static readonly DsnParam<string> UseProxyEnv = new(
        Name: UseProxyEnvName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [ProxyOnlyWithUseProxy.Instance],
        Validators: [],
        Default: null,
        Aliases: []);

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
        Default: null,
        Aliases: []);

    /// <summary>The private key for key-pair authentication.</summary>
    /// <remarks>The key is dropped when <see cref="PrivateKeyFile"/> is also set.</remarks>
    internal static readonly DsnParam<string> PrivateKey = new(
        Name: PrivateKeyName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [PreferPrivateKeyFile.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The path of the private key file for key-pair authentication.</summary>
    /// <remarks>When <see cref="PrivateKey"/> is also set, the key is read from the file.</remarks>
    internal static readonly DsnParam<string> PrivateKeyFile = new(
        Name: PrivateKeyFileName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [PreferPrivateKeyFile.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The login name.</summary>
    /// <remarks>
    /// The value is forwarded unchanged; it is declared so <see cref="OAuthPoolingNeedsUser"/> looks it up through the
    /// table. sf_core requires it for the authenticators that need it.
    /// </remarks>
    internal static readonly DsnParam<string> User = new(
        Name: UserName);

    /// <summary>The password of the login name.</summary>
    internal static readonly DsnParam<string> Password = new(
        Name: "PASSWORD");

    /// <summary>The MFA passcode.</summary>
    internal static readonly DsnParam<string> Passcode = new(
        Name: "PASSCODE");

    /// <summary>The token for OAuth, programmatic access token or workload identity authentication.</summary>
    internal static readonly DsnParam<string> Token = new(
        Name: "TOKEN");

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
        Default: RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false",
        Aliases: []);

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
        Default: null,
        Aliases: []);

    /// <summary>The OAuth client ID.</summary>
    internal static readonly DsnParam<string> OAuthClientId = new(
        Name: "OAUTHCLIENTID",
        Aliases: ["oauth_client_id"]);

    /// <summary>The OAuth client secret.</summary>
    internal static readonly DsnParam<string> OAuthClientSecret = new(
        Name: "OAUTHCLIENTSECRET",
        Aliases: ["oauth_client_secret"]);

    /// <summary>The OAuth scope requested.</summary>
    internal static readonly DsnParam<string> OAuthScope = new(
        Name: "OAUTHSCOPE",
        Aliases: ["oauth_scope"]);

    /// <summary>The identity provider's OAuth authorization endpoint.</summary>
    internal static readonly DsnParam<string> OAuthAuthorizationUrl = new(
        Name: "OAUTHAUTHORIZATIONURL",
        Aliases: ["oauth_authorization_url"]);

    /// <summary>The identity provider's OAuth token endpoint.</summary>
    internal static readonly DsnParam<string> OAuthTokenRequestUrl = new(
        Name: "OAUTHTOKENREQUESTURL",
        Aliases: ["oauth_token_request_url"]);

    /// <summary>The redirect URI of OAuth authorization code login.</summary>
    internal static readonly DsnParam<string> OAuthRedirectUri = new(
        Name: "OAUTHREDIRECTURI",
        Aliases: ["oauth_redirect_uri"]);

    /// <summary>Whether OAuth authorization code login asks for single-use refresh tokens.</summary>
    /// <remarks>A value other than <c>true</c> or <c>false</c> is dropped with a warning, so sf_core applies its default.</remarks>
    internal static readonly DsnParam<string> OAuthEnableSingleUseRefreshTokens = new(
        Name: "OAUTHENABLESINGLEUSEREFRESHTOKENS",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: ["oauth_enable_single_use_refresh_tokens"]);

    /// <summary>The platform that attests the workload identity.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityProvider = new(
        Name: WorkloadIdentityProviderName);

    /// <summary>The AWS STS host the workload identity attestation is sent to.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityHost = new(
        Name: "WORKLOAD_IDENTITY_HOST",
        Aliases: ["wif_host"]);

    /// <summary>The Entra ID resource the Azure workload identity token is requested for.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityEntraResource = new(
        Name: "WORKLOAD_IDENTITY_ENTRA_RESOURCE");

    /// <summary>The identities the workload identity impersonates, in order.</summary>
    internal static readonly DsnParam<string> WorkloadImpersonationPath = new(
        Name: "WORKLOAD_IMPERSONATION_PATH",
        Aliases: ["workload_identity_impersonation_path"]);

    /// <summary>The maximum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MaxPoolSize = new(
        Name: MaxPoolSizeName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.AtLeast(1)],
        Default: 10,
        Aliases: []);

    /// <summary>The minimum number of sessions in a pool partition.</summary>
    internal static readonly DsnParam<int> MinPoolSize = new(
        Name: MinPoolSizeName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.NonNegative, MinPoolSizeNotAboveMax.Instance, PasscodePoolingNeedsMfa.Instance],
        Default: 2,
        Aliases: []);

    /// <summary>How a pooled session is treated after its session context changes.</summary>
    internal static readonly DsnParam<ChangedSessionBehavior> ChangedSession = new(
        Name: ChangedSessionName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: ChangedSessionBehavior.Destroy,
        Aliases: []);

    /// <summary>How long a request waits for an idle pooled session.</summary>
    internal static readonly DsnParam<TimeSpan> WaitingForIdleSessionTimeout = new(
        Name: WaitingForIdleSessionTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [FiniteTimeout.Instance],
        Default: TimeSpan.FromSeconds(30),
        Aliases: []);

    /// <summary>How long a session may stay in a pool partition.</summary>
    internal static readonly DsnParam<TimeSpan> ExpirationTimeout = new(
        Name: ExpirationTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: TimeSpan.FromHours(1),
        Aliases: []);

    /// <summary>Whether a pool partition pools sessions.</summary>
    internal static readonly DsnParam<bool> PoolingEnabled = new(
        Name: PoolingEnabledName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [DisablePoolingForRestrictedAuthentication.Instance],
        Validators: [],
        Default: true,
        Aliases: []);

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
        Default: TimeSpan.FromSeconds(300),
        Aliases: []);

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
        Default: TimeSpan.FromSeconds(300),
        Aliases: []);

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
        Default: TimeSpan.FromSeconds(300),
        Aliases: []);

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
        Default: ClampMaxHttpRetries.MinimumRetries,
        Aliases: []);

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
        Default: false,
        Aliases: []);

    /// <summary>Whether a request that gets HTTP status 404 is retried.</summary>
    /// <remarks><c>true</c> adds 404 to <see cref="RetryExtraStatusCodes"/>; see <see cref="ForceRetryOn404"/>.</remarks>
    internal static readonly DsnParam<bool> ForceRetryOn404 = new(
        Name: ForceRetryOn404Name,
        Forwarding: DsnParamForwarding.Transposed,
        WriteHandlers: [Handlers.ForceRetryOn404.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: false,
        Aliases: []);

    /// <summary>The HTTP status codes, besides the ones sf_core always retries, that make a request retry.</summary>
    internal static readonly DsnParam<string> RetryExtraStatusCodes = new(
        Name: RetryExtraStatusCodesName,
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [Handlers.ForceRetryOn404.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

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
        Default: ClampMaxHttpRetries.MinimumRetries + 1,
        Aliases: []);

    /// <summary>How many seconds the external browser and OAuth authorization code flows wait for the browser's response.</summary>
    /// <remarks>It is not sent; <see cref="AuthenticationTimeout"/> is read from it for those authenticators.</remarks>
    internal static readonly DsnParam<int> BrowserResponseTimeout = new(
        Name: BrowserResponseTimeoutName,
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [Range<int>.NonNegative],
        Default: 120,
        Aliases: []);

    /// <summary>The bound on the interactive part of logging in, sent to sf_core as <c>authentication_timeout</c>.</summary>
    /// <remarks>See <see cref="AuthenticationTimeoutForAuthenticator"/>.</remarks>
    internal static readonly DsnParam<TimeSpan> AuthenticationTimeout = new(
        Name: "AUTHENTICATION_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [AuthenticationTimeoutForAuthenticator.Instance],
        Validators: [],
        Default: TimeSpan.FromSeconds(120),
        Aliases: []);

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
        Default: Timeout.InfiniteTimeSpan,
        Aliases: []);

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
        Default: TimeSpan.FromSeconds(120),
        Aliases: []);

    /// <summary>The path of a file holding the token, read in place of TOKEN.</summary>
    internal static readonly DsnParam<string> TokenFilePath = new(
        Name: "TOKEN_FILE_PATH",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether AWS workload identity login gets its token from AWS STS GetWebIdentityToken.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityAwsUseOutboundToken = new(
        Name: "WORKLOAD_IDENTITY_AWS_USE_OUTBOUND_TOKEN",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The path of a PEM file of the root certificates trusted instead of the system's.</summary>
    internal static readonly DsnParam<string> CustomRootStorePath = new(
        Name: "CUSTOM_ROOT_STORE_PATH",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>The lowest TLS version the connection accepts.</summary>
    internal static readonly DsnParam<string> MinTlsVersion = new(
        Name: "MIN_TLS_VERSION");

    /// <summary>The highest TLS version the connection accepts.</summary>
    internal static readonly DsnParam<string> MaxTlsVersion = new(
        Name: "MAX_TLS_VERSION");

    /// <summary>Whether and how certificates are checked against their revocation lists.</summary>
    internal static readonly DsnParam<string> CrlCheckMode = new(
        Name: "CRL_CHECK_MODE");

    /// <summary>The first wait between attempts of an HTTP request, in milliseconds.</summary>
    internal static readonly DsnParam<string> RetryBackoffBaseMs = new(
        Name: "RETRY_BACKOFF_BASE_MS");

    /// <summary>The factor each wait between attempts of an HTTP request grows by.</summary>
    internal static readonly DsnParam<string> RetryBackoffFactor = new(
        Name: "RETRY_BACKOFF_FACTOR");

    /// <summary>The longest wait between attempts of an HTTP request, in milliseconds.</summary>
    internal static readonly DsnParam<string> RetryBackoffCapMs = new(
        Name: "RETRY_BACKOFF_CAP_MS");

    /// <summary>Whether the waits between attempts of an HTTP request are randomized.</summary>
    internal static readonly DsnParam<string> RetryBackoffJitter = new(
        Name: "RETRY_BACKOFF_JITTER");

    /// <summary>Whether <c>connections.toml</c> is read even when other users can access it.</summary>
    internal static readonly DsnParam<string> UnsafeSkipConfigFilePermissionsCheck = new(
        Name: "UNSAFE_SKIP_CONFIG_FILE_PERMISSIONS_CHECK");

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
        Default: null,
        Aliases: []);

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
        Default: null,
        Aliases: []);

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
        Default: null,
        Aliases: []);

    /// <summary>Inactivity timeout for result chunk downloads, in seconds. Unset means no timeout in this driver.</summary>
    /// <remarks>When unset or blank, the value sent comes from <c>SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT</c>, in seconds.</remarks>
    internal static readonly DsnParam<long?> ChunkDownloadReadTimeout = new(
        Name: "CHUNK_DOWNLOAD_READ_TIMEOUT",
        Forwarding: DsnParamForwarding.Forwarded,
        WriteHandlers: [],
        ReadHandlers: [new EnvironmentSeconds(EnvVars.ChunkDownloadIdleTimeout, EnvironmentFacade.Instance)],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>
    /// Whether TIMESTAMP_LTZ values are read in the session's TIMEZONE instead of the machine's local time zone.
    /// </summary>
    internal static readonly DsnParam<bool> HonorSessionTimezone = new(
        Name: "HONORSESSIONTIMEZONE",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: false,
        Aliases: []);

    private readonly List<DsnParam> _params;
    private readonly Dictionary<string, DsnParam> _byName;

    /// <summary>Creates a table of <paramref name="parameters"/>, in the order given.</summary>
    /// <exception cref="ArgumentException">Thrown when two names or aliases are the same, ignoring case.</exception>
    internal DsnParamsRegistry(IEnumerable<DsnParam> parameters)
    {
        _params = [.. parameters];
        _byName = _params
            .SelectMany(param => param.Aliases.Prepend(param.Name).Select(name => (Name: name, Param: param)))
            .ToDictionary(entry => entry.Name, entry => entry.Param, StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>The parameters of the dotnet driver.</summary>
    internal static DsnParamsRegistry Instance { get; } = new(
    [
        Account,
        Host,
        Port,
        ConnectionName,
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
        QueryTag,
        Timezone,
        ClientSessionKeepAlive,
        ClientSessionKeepAliveHeartbeatFrequency,
        ClientPrefetchThreads,
        DotnetQueryResultFormat,
        LogQueryText,
        LogQueryParameters,
        LogMaxQueryLength,
        Authenticator,
        PrivateKey,
        PrivateKeyFile,
        PrivateKeyPassword,
        User,
        Password,
        Passcode,
        Token,
        ClientStoreTemporaryCredential,
        DisableConsoleLogin,
        OAuthClientId,
        OAuthClientSecret,
        OAuthScope,
        OAuthAuthorizationUrl,
        OAuthTokenRequestUrl,
        OAuthRedirectUri,
        OAuthEnableSingleUseRefreshTokens,
        WorkloadIdentityProvider,
        WorkloadIdentityHost,
        WorkloadIdentityEntraResource,
        WorkloadImpersonationPath,
        UseProxy,
        ProxyHost,
        ProxyPort,
        ProxyUser,
        ProxyPassword,
        NonProxyHosts,
        NoProxy,
        UseProxyEnv,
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
        TokenFilePath,
        WorkloadIdentityAwsUseOutboundToken,
        CustomRootStorePath,
        MinTlsVersion,
        MaxTlsVersion,
        CrlCheckMode,
        RetryBackoffBaseMs,
        RetryBackoffFactor,
        RetryBackoffCapMs,
        RetryBackoffJitter,
        UnsafeSkipConfigFilePermissionsCheck,
        ChunkDownloadReadTimeout,
        HonorSessionTimezone,
    ]);

    /// <summary>Returns the parameters, in the order they were given.</summary>
    public IEnumerator<DsnParam> GetEnumerator() => _params.GetEnumerator();

    /// <inheritdoc />
    IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

    /// <summary>Gets the parameter named <paramref name="name"/>, or that has it as an alias, ignoring case.</summary>
    /// <returns><see langword="true"/> when the table has the parameter.</returns>
    internal bool TryGet(string name, [NotNullWhen(true)] out DsnParam? param) => _byName.TryGetValue(name, out param);

    /// <summary>Returns the key <paramref name="key"/> is stored under: the parameter's name for an alias, otherwise the key itself.</summary>
    internal string StoredKey(string key) =>
        TryGet(key, out var param) && !string.Equals(key, param.Name, StringComparison.OrdinalIgnoreCase) ? param.Name : key;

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
