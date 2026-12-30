using System.Collections;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.InteropServices;
using Snowflake.Data.Configuration;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Core.Dsn;

/// <summary>
/// The connection-string parameters the wrapper accepts, and how each is rewritten, read, validated and forwarded to
/// sf_core.
/// </summary>
/// <remarks>
/// Only a <see cref="DsnParamForwarding.Forwarded"/> parameter is sent to sf_core, under the canonical name of its
/// <see cref="DsnParam.Core"/>; a key that has no entry is not sent, and a warning names it. A forwarded parameter takes
/// its name and aliases from the nested <c>CoreParams</c> class, which <c>Snowflake.Data.Generators</c> generates from
/// sf_core's parameter registry in the other part of this class.
/// </remarks>
internal sealed partial class DsnParamsRegistry : IEnumerable<DsnParam>
{
    /// <summary>The name of the <see cref="ConnectionTimeout"/> parameter.</summary>
    internal const string ConnectionTimeoutName = "CONNECTION_TIMEOUT";

    /// <summary>The name of the <see cref="RetryTimeout"/> parameter.</summary>
    internal const string RetryTimeoutName = "RETRY_TIMEOUT";

    /// <summary>The name of the <see cref="UseProxy"/> parameter.</summary>
    internal const string UseProxyName = "USEPROXY";

    /// <summary>The name of the <see cref="NonProxyHosts"/> parameter.</summary>
    internal const string NonProxyHostsName = "NONPROXYHOSTS";

    /// <summary>The name of the <see cref="DisableRetry"/> parameter.</summary>
    internal const string DisableRetryName = "DISABLERETRY";

    /// <summary>The name of the <see cref="MaxHttpRetries"/> parameter.</summary>
    internal const string MaxHttpRetriesName = "MAXHTTPRETRIES";

    /// <summary>The name of the <see cref="ForceRetryOn404"/> parameter.</summary>
    internal const string ForceRetryOn404Name = "FORCERETRYON404";

    /// <summary>The name of the <see cref="PoolingEnabled"/> parameter.</summary>
    internal const string PoolingEnabledName = "POOLINGENABLED";

    /// <summary>The name of the <see cref="MaxPoolSize"/> parameter.</summary>
    internal const string MaxPoolSizeName = "MAXPOOLSIZE";

    /// <summary>The name of the <see cref="MinPoolSize"/> parameter.</summary>
    internal const string MinPoolSizeName = "MINPOOLSIZE";

    /// <summary>The name of the <see cref="BrowserResponseTimeout"/> parameter.</summary>
    internal const string BrowserResponseTimeoutName = "BROWSER_RESPONSE_TIMEOUT";

    /// <summary>The name of the <see cref="WaitingForIdleSessionTimeout"/> parameter.</summary>
    internal const string WaitingForIdleSessionTimeoutName = "WAITINGFORIDLESESSIONTIMEOUT";

    /// <summary>The name of the <see cref="ChangedSession"/> parameter.</summary>
    internal const string ChangedSessionName = "CHANGEDSESSION";

    /// <summary>The name of the <see cref="ExpirationTimeout"/> parameter.</summary>
    internal const string ExpirationTimeoutName = "EXPIRATIONTIMEOUT";

    /// <summary>The name of the <see cref="ClientTelemetryEnabled"/> parameter.</summary>
    internal const string ClientTelemetryEnabledName = "CLIENT_TELEMETRY_ENABLED";

    /// <summary>The account identifier.</summary>
    /// <remarks>
    /// Sent as written. sf_core requires it, checks its characters, and builds the host from it; an identifier that names
    /// a region, such as <c>myaccount.us-east-1</c>, keeps the region in the host.
    /// </remarks>
    internal static readonly DsnParam<string> Account = DsnParam.Forward<string>(CoreParams.Account);

    /// <summary>The host name of the Snowflake service.</summary>
    /// <remarks>An empty value counts as not set, so sf_core builds the host from the account.</remarks>
    internal static readonly DsnParam<string> Host = DsnParam.Forward<string>(CoreParams.Host) with
    {
        WriteHandlers = [DropEmptyValue.Instance],
    };

    /// <summary>The port of the Snowflake service.</summary>
    internal static readonly DsnParam<string> Port = DsnParam.Forward<string>(CoreParams.Port);

    /// <summary>The <c>connections.toml</c> profile sf_core reads the connection from.</summary>
    internal static readonly DsnParam<string> ConnectionName = DsnParam.Forward<string>(CoreParams.ConnectionName);

    /// <summary>Whether underscores in a host built from the account are kept rather than replaced by <c>-</c>.</summary>
    /// <remarks>A value other than <c>true</c> or <c>false</c> is dropped with a warning, so underscores are replaced.</remarks>
    internal static readonly DsnParam<string> AllowUnderscoresInHost = DsnParam.Forward<string>(CoreParams.PreserveUnderscoresInHostname) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
    };

    /// <summary>The scheme of the Snowflake service URL, also accepted as PROTOCOL.</summary>
    /// <remarks>A value other than <c>https</c> logs a warning.</remarks>
    internal static readonly DsnParam<string> Scheme = DsnParam.Forward<string>(CoreParams.Protocol) with
    {
        ReadHandlers = [WarnInsecureScheme.Instance],
    };

    /// <summary>Whether the connection uses TLS, sent as written. sf_core reads it in preference to the scheme.</summary>
    /// <remarks><c>false</c> logs a warning, as a plain http scheme does.</remarks>
    internal static readonly DsnParam<string> Ssl = DsnParam.Forward<string>(CoreParams.Ssl) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers = [WarnSslDisabled.Instance],
    };

    /// <summary>The secondary roles activated at login.</summary>
    /// <remarks>For backward compatibility, the value is upper-cased.</remarks>
    internal static readonly DsnParam<string> SecondaryRoles = DsnParam.Forward<string>(CoreParams.SecondaryRoles) with
    {
        WriteHandlers = [UpperCaseValue.Instance],
    };

    /// <summary>The application name reported to Snowflake.</summary>
    /// <remarks>
    /// For backward compatibility, the default is the name of the running process; sf_core would otherwise report the
    /// driver name. An empty value also uses the default.
    /// </remarks>
    internal static readonly DsnParam<string> Application = DsnParam.Forward<string>(CoreParams.Application) with
    {
        Validators = [new ApplicationName(DriverMetadata.ProcessName)],
        Default = DriverMetadata.ProcessName,
    };

    /// <summary>Whether the server checks at login that the database, schema and warehouse exist.</summary>
    /// <remarks>For backward compatibility, the default is <c>true</c>; sf_core sends nothing when it is not set.</remarks>
    internal static readonly DsnParam<string> ValidateDefaultParameters = DsnParam.Forward<string>(CoreParams.ValidateDefaultParameters) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
        Default = "true",
    };

    /// <summary>The database the session uses.</summary>
    internal static readonly DsnParam<string> Db = DsnParam.Forward<string>(CoreParams.Database) with
    {
        WriteHandlers = [QuotedObjectName.Instance],
    };

    /// <summary>The schema the session uses.</summary>
    internal static readonly DsnParam<string> Schema = DsnParam.Forward<string>(CoreParams.Schema) with
    {
        WriteHandlers = [QuotedObjectName.Instance],
    };

    /// <summary>The warehouse the session uses.</summary>
    internal static readonly DsnParam<string> Warehouse = DsnParam.Forward<string>(CoreParams.Warehouse) with
    {
        WriteHandlers = [QuotedObjectName.Instance],
    };

    /// <summary>The role the session uses.</summary>
    internal static readonly DsnParam<string> Role = DsnParam.Forward<string>(CoreParams.Role) with
    {
        WriteHandlers = [QuotedObjectName.Instance],
    };

    /// <summary>Whether the SAML postback URL check is skipped.</summary>
    internal static readonly DsnParam<string> DisableSamlUrlCheck = DsnParam.Forward<string>(CoreParams.DisableSamlUrlCheck) with
    {
        WriteHandlers = [TrimValue.Instance],
    };

    /// <summary>Whether the MFA passcode is appended to the password.</summary>
    internal static readonly DsnParam<string> PasscodeInPassword = DsnParam.Forward<string>(CoreParams.PasscodeInPassword) with
    {
        WriteHandlers = [TrimValue.Instance],
    };

    /// <summary>Whether retried requests report why they were retried.</summary>
    internal static readonly DsnParam<string> IncludeRetryReason = DsnParam.Forward<string>(CoreParams.IncludeRetryReason) with
    {
        WriteHandlers = [TrimValue.Instance],
    };

    /// <summary>Whether the query context cache is disabled.</summary>
    internal static readonly DsnParam<string> DisableQueryContextCache = DsnParam.Forward<string>(CoreParams.DisableQueryContextCache) with
    {
        WriteHandlers = [TrimValue.Instance],
    };

    /// <summary>Whether file transfers to GCS use a downscoped credential.</summary>
    internal static readonly DsnParam<string> GcsUseDownscopedCredential = DsnParam.Forward<string>(CoreParams.GcsUseDownscopedCredential) with
    {
        WriteHandlers = [TrimValue.Instance],
    };

    /// <summary>The query tag of the session.</summary>
    internal static readonly DsnParam<string> QueryTag = DsnParam.Forward<string>(CoreParams.QueryTag);

    /// <summary>The time zone of the session.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> Timezone = DsnParam.Forward<string>(CoreParams.Timezone);

    /// <summary>Set to <c>false</c> to send no telemetry for the connection, whatever the server's session parameter says.</summary>
    /// <remarks>
    /// A value other than a boolean is dropped with a warning. When set, it is sent as the value of
    /// <see cref="ClientTelemetryOptin"/>, replacing any <c>client_telemetry_optin</c> the connection string sets.
    /// sf_core's CLIENT_TELEMETRY_ENABLED is the server's session parameter, not this setting.
    /// </remarks>
    internal static readonly DsnParam<bool?> ClientTelemetryEnabled = new(
        Name: ClientTelemetryEnabledName,
        Forwarding: DsnParamForwarding.Transposed,
        WriteHandlers: [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>Whether the connection sends telemetry, under the name sf_core reads it as.</summary>
    /// <remarks>
    /// sf_core decides at login: not when this is <c>false</c>; otherwise as the server's CLIENT_TELEMETRY_ENABLED
    /// session parameter says, and yes when the server does not return it.
    /// </remarks>
    internal static readonly DsnParam<bool?> ClientTelemetryOptin = DsnParam.Forward<bool?>(CoreParams.ClientTelemetryOptin) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers = [OptinFromClientTelemetryEnabled.Instance],
    };

    /// <summary>The number of buffered telemetry records of a connection that triggers a flush, from 1 to 10000.</summary>
    /// <remarks>When the connection string does not set it, the default set with <see cref="SessionTelemetryModuleFacade.SetFlushSize"/> is sent.</remarks>
    internal static readonly DsnParam<int?> TelemetryFlushSize = DsnParam.Forward<int?>(CoreParams.TelemetryFlushSize) with
    {
        ReadHandlers = [TelemetryDefaultValue.FlushSize(TelemetryFlushDefaults.Shared)],
        Validators = [Range<int>.Between(1, TelemetryFlushDefaults.MaxFlushSize)],
    };

    /// <summary>How often, in milliseconds, an open connection flushes its buffered telemetry, from 1000 to 86400000.</summary>
    /// <remarks>When the connection string does not set it, the default set with <see cref="SessionTelemetryModuleFacade.SetFlushInterval"/> is sent.</remarks>
    internal static readonly DsnParam<int?> TelemetryFlushIntervalMs = DsnParam.Forward<int?>(CoreParams.TelemetryFlushIntervalMs) with
    {
        ReadHandlers = [TelemetryDefaultValue.FlushIntervalMs(TelemetryFlushDefaults.Shared)],
        Validators = [Range<int>.Between(TelemetryFlushDefaults.MinFlushIntervalMs, TelemetryFlushDefaults.MaxFlushIntervalMs)],
    };

    /// <summary>Whether the session is kept alive while the connection is idle.</summary>
    internal static readonly DsnParam<string> ClientSessionKeepAlive = DsnParam.Forward<string>(CoreParams.ClientSessionKeepAlive);

    /// <summary>How many seconds pass between the heartbeats that keep the session alive.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> ClientSessionKeepAliveHeartbeatFrequency = DsnParam.Forward<string>(CoreParams.ClientSessionKeepAliveHeartbeatFrequency);

    /// <summary>How many threads fetch result chunks.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> ClientPrefetchThreads = DsnParam.Forward<string>(CoreParams.ClientPrefetchThreads);

    /// <summary>The result format the server sends query results in, <c>ARROW</c> or <c>JSON</c>.</summary>
    /// <remarks>sf_core sends it to the server as a session parameter at login.</remarks>
    internal static readonly DsnParam<string> DotnetQueryResultFormat = DsnParam.Forward<string>(CoreParams.DotnetQueryResultFormat);

    /// <summary>Whether query text is logged.</summary>
    internal static readonly DsnParam<string> LogQueryText = DsnParam.Forward<string>(CoreParams.LogQueryText);

    /// <summary>Whether query parameters are logged.</summary>
    internal static readonly DsnParam<string> LogQueryParameters = DsnParam.Forward<string>(CoreParams.LogQueryParameters);

    /// <summary>The longest query text that is logged.</summary>
    internal static readonly DsnParam<string> LogMaxQueryLength = DsnParam.Forward<string>(CoreParams.LogMaxQueryLength);

    /// <summary>The password of an encrypted private key.</summary>
    /// <remarks>
    /// The parameter is declared so <see cref="DisablePoolingForRestrictedAuthentication"/> looks it up through the table.
    /// </remarks>
    internal static readonly DsnParam<string> PrivateKeyPassword = DsnParam.Forward<string>(CoreParams.PrivateKeyPassword);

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
    internal static readonly DsnParam<string> ProxyHost = DsnParam.Forward<string>(CoreParams.ProxyHost) with
    {
        WriteHandlers = [DropEmptyValue.Instance],
        ReadHandlers = [ProxyOnlyWithUseProxy.Instance],
    };

    /// <summary>The port of the proxy.</summary>
    internal static readonly DsnParam<string> ProxyPort = DsnParam.Forward<string>(CoreParams.ProxyPort) with
    {
        WriteHandlers = [DropEmptyValue.Instance],
        ReadHandlers = [ProxyOnlyWithUseProxy.Instance],
    };

    /// <summary>The user name for the proxy.</summary>
    internal static readonly DsnParam<string> ProxyUser = DsnParam.Forward<string>(CoreParams.ProxyUser) with
    {
        WriteHandlers = [DropEmptyValue.Instance],
        ReadHandlers = [ProxyOnlyWithUseProxy.Instance],
    };

    /// <summary>The password for the proxy.</summary>
    internal static readonly DsnParam<string> ProxyPassword = DsnParam.Forward<string>(CoreParams.ProxyPassword) with
    {
        WriteHandlers = [DropEmptyValue.Instance],
        ReadHandlers = [ProxyOnlyWithUseProxy.Instance],
    };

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
    internal static readonly DsnParam<string> NoProxy = DsnParam.Forward<string>(CoreParams.NoProxy) with
    {
        ReadHandlers = [NoProxyFromNonProxyHosts.Instance],
        Default = string.Empty,
    };

    /// <summary>Whether the proxy is read from the HTTP_PROXY, HTTPS_PROXY and NO_PROXY environment variables.</summary>
    /// <remarks>
    /// It reads as empty unless USEPROXY is <c>true</c>, as the other proxy keys do. When it is not sent, sf_core does
    /// not read the environment for this driver. A proxy the other keys describe takes precedence.
    /// </remarks>
    internal static readonly DsnParam<string> UseProxyEnv = DsnParam.Forward<string>(CoreParams.UseProxyEnv) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
        ReadHandlers = [ProxyOnlyWithUseProxy.Instance],
    };

    /// <summary>How the connection checks certificate revocation: <c>ENABLED</c>, <c>ADVISORY</c> or <c>DISABLED</c>.</summary>
    /// <remarks>Not setting it disables the check, as in the old driver. <c>NATIVE</c> reads as <c>ENABLED</c>; see <see cref="NormalizeCertRevocationMode"/>.</remarks>
    internal static readonly DsnParam<string> CertRevocationCheckMode = DsnParam.Forward<string>(CoreParams.CrlCheckMode) with
    {
        WriteHandlers = [NormalizeCertRevocationMode.Instance],
        Validators = [CertRevocationMode.Instance],
    };

    /// <summary>Whether certificate revocation lists are cached on disk.</summary>
    /// <remarks>Sent as written; sf_core caches on disk unless it is <c>false</c>.</remarks>
    internal static readonly DsnParam<bool> EnableCrlDiskCaching = DsnParam.Forward<bool>(CoreParams.CrlEnableDiskCaching) with
    {
        Default = true,
    };

    /// <summary>Whether certificate revocation lists are cached in memory.</summary>
    /// <remarks>Sent as written; sf_core caches in memory unless it is <c>false</c>.</remarks>
    internal static readonly DsnParam<bool> EnableCrlInMemoryCaching = DsnParam.Forward<bool>(CoreParams.CrlEnableMemoryCaching) with
    {
        Default = true,
    };

    /// <summary>Whether a certificate that names no revocation list passes the revocation check.</summary>
    /// <remarks>Sent as written; sf_core rejects such a certificate unless it is <c>true</c>.</remarks>
    internal static readonly DsnParam<bool> AllowCertificatesWithoutCrlUrl = DsnParam.Forward<bool>(CoreParams.CrlAllowCertificatesWithoutCrlUrl) with
    {
        Default = false,
    };

    /// <summary>The seconds a download of a certificate revocation list may take.</summary>
    /// <remarks>Sent as written. It must be greater than zero, which sf_core does not check.</remarks>
    internal static readonly DsnParam<int> CrlDownloadTimeout = DsnParam.Forward<int>(CoreParams.CrlHttpTimeout) with
    {
        Validators = [Range<int>.AtLeast(1)],
        Default = 10,
    };

    /// <summary>The most bytes a certificate revocation list may have.</summary>
    /// <remarks>Sent as written. It must be greater than zero; sf_core reads a value that is not as its default.</remarks>
    internal static readonly DsnParam<long> CrlDownloadMaxSize = DsnParam.Forward<long>(CoreParams.CrlMaxDownloadSize) with
    {
        Validators = [Range<long>.AtLeast(1)],
        Default = 20 * 1024 * 1024,
    };

    /// <summary>The number of connections the Windows .NET Framework opens to one server.</summary>
    /// <remarks>It has no effect in this driver, which logs that it is ignored.</remarks>
    internal static readonly DsnParam<string> ServicePointConnectionLimit = new(
        Name: "SERVICE_POINT_CONNECTION_LIMIT",
        Forwarding: DsnParamForwarding.Unsupported,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: null,
        Aliases: []);

    /// <summary>How the session authenticates.</summary>
    /// <remarks>
    /// Left unset, sf_core selects key-pair authentication when a private key is set and password authentication
    /// otherwise. sf_core checks the value itself.
    /// </remarks>
    internal static readonly DsnParam<string> Authenticator = DsnParam.Forward<string>(CoreParams.Authenticator) with
    {
        WriteHandlers = [TrimValue.Instance],
        Validators = [OAuthPoolingNeedsUser.Instance],
    };

    /// <summary>The private key for key-pair authentication.</summary>
    /// <remarks>The key is dropped when <see cref="PrivateKeyFile"/> is also set.</remarks>
    internal static readonly DsnParam<string> PrivateKey = DsnParam.Forward<string>(CoreParams.PrivateKey) with
    {
        WriteHandlers = [PreferPrivateKeyFile.Instance],
    };

    /// <summary>The path of the private key file for key-pair authentication.</summary>
    /// <remarks>When <see cref="PrivateKey"/> is also set, the key is read from the file.</remarks>
    internal static readonly DsnParam<string> PrivateKeyFile = DsnParam.Forward<string>(CoreParams.PrivateKeyFile) with
    {
        WriteHandlers = [PreferPrivateKeyFile.Instance],
    };

    /// <summary>The login name.</summary>
    /// <remarks>
    /// The value is forwarded unchanged; it is declared so <see cref="OAuthPoolingNeedsUser"/> looks it up through the
    /// table. sf_core requires it for the authenticators that need it.
    /// </remarks>
    internal static readonly DsnParam<string> User = DsnParam.Forward<string>(CoreParams.User);

    /// <summary>The password of the login name.</summary>
    internal static readonly DsnParam<string> Password = DsnParam.Forward<string>(CoreParams.Password);

    /// <summary>The MFA passcode.</summary>
    internal static readonly DsnParam<string> Passcode = DsnParam.Forward<string>(CoreParams.Passcode);

    /// <summary>The token for OAuth, programmatic access token or workload identity authentication.</summary>
    internal static readonly DsnParam<string> Token = DsnParam.Forward<string>(CoreParams.Token);

    /// <summary>Whether ID, OAuth and MFA tokens are kept in the operating system's credential store.</summary>
    /// <remarks>For backward compatibility, the default is <c>true</c> on Windows and <c>false</c> elsewhere.</remarks>
    internal static readonly DsnParam<string> ClientStoreTemporaryCredential = DsnParam.Forward<string>(CoreParams.ClientStoreTemporaryCredential) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
        Default = RuntimeInformation.IsOSPlatform(OSPlatform.Windows) ? "true" : "false",
    };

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
    internal static readonly DsnParam<string> OAuthClientId = DsnParam.Forward<string>(CoreParams.OauthClientId);

    /// <summary>The OAuth client secret.</summary>
    internal static readonly DsnParam<string> OAuthClientSecret = DsnParam.Forward<string>(CoreParams.OauthClientSecret);

    /// <summary>The OAuth scope requested.</summary>
    internal static readonly DsnParam<string> OAuthScope = DsnParam.Forward<string>(CoreParams.OauthScope);

    /// <summary>The identity provider's OAuth authorization endpoint.</summary>
    internal static readonly DsnParam<string> OAuthAuthorizationUrl = DsnParam.Forward<string>(CoreParams.OauthAuthorizationUrl);

    /// <summary>The identity provider's OAuth token endpoint.</summary>
    internal static readonly DsnParam<string> OAuthTokenRequestUrl = DsnParam.Forward<string>(CoreParams.OauthTokenRequestUrl);

    /// <summary>The redirect URI of OAuth authorization code login.</summary>
    internal static readonly DsnParam<string> OAuthRedirectUri = DsnParam.Forward<string>(CoreParams.OauthRedirectUri);

    /// <summary>Whether OAuth authorization code login asks for single-use refresh tokens.</summary>
    /// <remarks>A value other than <c>true</c> or <c>false</c> is dropped with a warning, so sf_core applies its default.</remarks>
    internal static readonly DsnParam<string> OAuthEnableSingleUseRefreshTokens = DsnParam.Forward<string>(CoreParams.OauthEnableSingleUseRefreshTokens) with
    {
        WriteHandlers = [TrimValue.Instance, DropInvalidBoolean.Instance],
    };

    /// <summary>The platform that attests the workload identity.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityProvider = DsnParam.Forward<string>(CoreParams.WorkloadIdentityProvider);

    /// <summary>The AWS STS host the workload identity attestation is sent to.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityHost = DsnParam.Forward<string>(CoreParams.WifHost);

    /// <summary>The Entra ID resource the Azure workload identity token is requested for.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityEntraResource = DsnParam.Forward<string>(CoreParams.WorkloadIdentityEntraResource);

    /// <summary>The identities the workload identity impersonates, in order.</summary>
    internal static readonly DsnParam<string> WorkloadImpersonationPath = DsnParam.Forward<string>(CoreParams.WorkloadIdentityImpersonationPath);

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

    /// <summary>The bound on logging in.</summary>
    /// <remarks>
    /// The value read is the smallest that CONNECTION_TIMEOUT, RETRY_TIMEOUT and this parameter give when set; see
    /// <see cref="MinOfLoginTimeouts"/>. When none is set it is 300 seconds, the old driver's connection timeout, not
    /// sf_core's default.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> LoginTimeout = DsnParam.Forward<TimeSpan>(CoreParams.LoginTimeout) with
    {
        ReadHandlers = [InfiniteUnlessPositive.Instance, MinOfLoginTimeouts.Instance],
        Default = TimeSpan.FromSeconds(300),
    };

    /// <summary>
    /// Whether <c>GetValue</c> returns the digits of a FIXED value the previous driver could not turn into a number.
    /// </summary>
    internal static readonly DsnParam<bool> AllowNumberOverflowAsString = new(
        Name: "ALLOW_NUMBER_OVERFLOW_AS_STRING",
        Forwarding: DsnParamForwarding.WrapperOnly,
        WriteHandlers: [],
        ReadHandlers: [],
        Validators: [],
        Default: false,
        Aliases: []);

    /// <summary>How long opening a session may take.</summary>
    /// <remarks>
    /// The value read is at most <see cref="RetryTimeout"/>. sf_core has no parameter of this name today, so it is read
    /// into <see cref="LoginTimeout"/> rather than sent.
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
    /// TODO(SNOW-4534213): the value does not bound the login retries yet.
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
    internal static readonly DsnParam<string> RetryExtraStatusCodes = DsnParam.Forward<string>(CoreParams.RetryExtraStatusCodes) with
    {
        WriteHandlers = [Handlers.ForceRetryOn404.Instance],
    };

    /// <summary>The number of attempts an HTTP request gets, the first included.</summary>
    /// <remarks>
    /// When the caller sets none of this, DISABLERETRY and MAXHTTPRETRIES, it is 8, the old driver's 7 retries after
    /// the first attempt, not sf_core's default; see <see cref="AttemptsFromLegacyRetryKeys"/>.
    /// </remarks>
    internal static readonly DsnParam<int> RetryMaxAttempts = DsnParam.Forward<int>(CoreParams.RetryMaxAttempts) with
    {
        ReadHandlers = [AttemptsFromLegacyRetryKeys.Instance],
        Default = ClampMaxHttpRetries.MinimumRetries + 1,
    };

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

    /// <summary>The bound on the interactive part of logging in.</summary>
    /// <remarks>See <see cref="AuthenticationTimeoutForAuthenticator"/>.</remarks>
    internal static readonly DsnParam<TimeSpan> AuthenticationTimeout = DsnParam.Forward<TimeSpan>(CoreParams.AuthenticationTimeout) with
    {
        ReadHandlers = [AuthenticationTimeoutForAuthenticator.Instance],
        Default = TimeSpan.FromSeconds(120),
    };

    /// <summary>How long cancelling a query waits for the request that aborts it.</summary>
    /// <remarks>
    /// Zero returns at once, and the default, as for a negative value, waits until the request ends, as the old driver did.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> CleanupWait = DsnParam.Forward<TimeSpan>(CoreParams.CleanupWait) with
    {
        ReadHandlers = [WholeSecondsKeepingInfinite.Instance],
        Default = Timeout.InfiniteTimeSpan,
    };

    /// <summary>How long the request that aborts a cancelled query may take.</summary>
    /// <remarks>
    /// A negative value reads as 120 seconds, the bound the old driver left on the request, rather than as no bound.
    /// </remarks>
    internal static readonly DsnParam<TimeSpan> AbortRequestTimeout = DsnParam.Forward<TimeSpan>(CoreParams.AbortRequestTimeout) with
    {
        ReadHandlers = [new InfiniteUsesDefault(TimeSpan.FromSeconds(120))],
        Default = TimeSpan.FromSeconds(120),
    };

    /// <summary>The path of a file holding the token, read in place of TOKEN.</summary>
    /// <remarks>
    /// sf_core reads the file at every login. <see cref="DisablePoolingForRestrictedAuthentication"/> turns pooling off
    /// by default when it is set.
    /// </remarks>
    internal static readonly DsnParam<string> TokenFilePath = DsnParam.Forward<string>(CoreParams.TokenFilePath);

    /// <summary>Whether AWS workload identity login gets its token from AWS STS GetWebIdentityToken.</summary>
    internal static readonly DsnParam<string> WorkloadIdentityAwsUseOutboundToken = DsnParam.Forward<string>(CoreParams.WorkloadIdentityAwsUseOutboundToken);

    /// <summary>The path of a PEM file of the root certificates trusted instead of the system's.</summary>
    internal static readonly DsnParam<string> CustomRootStorePath = DsnParam.Forward<string>(CoreParams.CustomRootStorePath);

    /// <summary>The lowest TLS version the connection accepts.</summary>
    internal static readonly DsnParam<string> MinTlsVersion = DsnParam.Forward<string>(CoreParams.MinTlsVersion);

    /// <summary>The highest TLS version the connection accepts.</summary>
    internal static readonly DsnParam<string> MaxTlsVersion = DsnParam.Forward<string>(CoreParams.MaxTlsVersion);

    /// <summary>The first wait between attempts of an HTTP request, in milliseconds.</summary>
    internal static readonly DsnParam<string> RetryBackoffBaseMs = DsnParam.Forward<string>(CoreParams.RetryBackoffBaseMs);

    /// <summary>The factor each wait between attempts of an HTTP request grows by.</summary>
    internal static readonly DsnParam<string> RetryBackoffFactor = DsnParam.Forward<string>(CoreParams.RetryBackoffFactor);

    /// <summary>The longest wait between attempts of an HTTP request, in milliseconds.</summary>
    internal static readonly DsnParam<string> RetryBackoffCapMs = DsnParam.Forward<string>(CoreParams.RetryBackoffCapMs);

    /// <summary>Whether the waits between attempts of an HTTP request are randomized.</summary>
    internal static readonly DsnParam<string> RetryBackoffJitter = DsnParam.Forward<string>(CoreParams.RetryBackoffJitter);

    /// <summary>Whether <c>connections.toml</c> is read even when other users can access it.</summary>
    internal static readonly DsnParam<string> UnsafeSkipConfigFilePermissionsCheck = DsnParam.Forward<string>(CoreParams.UnsafeSkipConfigFilePermissionsCheck);

    /// <summary>How long a downloaded CRL stays valid, in seconds.</summary>
    /// <remarks>
    /// When unset or blank, the value sent comes from <c>SF_CRL_VALIDITY_TIME</c>, in days. A negative value is rejected as
    /// an invalid connection string.
    /// </remarks>
    internal static readonly DsnParam<long?> CrlValidityTime = DsnParam.Forward<long?>(CoreParams.CrlValidityTime) with
    {
        ReadHandlers = [new EnvironmentDaysInSeconds(EnvVars.CrlValidityTime, 36_500, EnvironmentFacade.Instance)],
        Validators = [Range<long>.Between(0, 36_500 * EnvironmentDaysInSeconds.SecondsPerDay)],
    };

    private static readonly EnvironmentDaysInSeconds CrlCacheRemovalDelayFromEnvironment =
        new(EnvVars.CrlCacheRemovalDelay, 36_500, EnvironmentFacade.Instance);

    /// <summary>How long an expired CRL stays in the disk cache, in seconds.</summary>
    /// <remarks>
    /// When unset or blank, the value sent comes from <c>SF_CRL_CACHE_REMOVAL_DELAY</c>, in days. A negative value is
    /// rejected as an invalid connection string. A value set here does not start sf_core's cache cleanup; see
    /// <see cref="CrlCacheStartCleanup"/>.
    /// </remarks>
    internal static readonly DsnParam<long?> CrlOnDiskCacheRemovalDelay = DsnParam.Forward<long?>(CoreParams.CrlOnDiskCacheRemovalDelay) with
    {
        ReadHandlers = [CrlCacheRemovalDelayFromEnvironment],
        Validators = [Range<long>.Between(0, 36_500 * EnvironmentDaysInSeconds.SecondsPerDay)],
    };

    /// <summary>Whether sf_core starts its CRL cache cleanup, which removes expired CRL files.</summary>
    /// <remarks>
    /// When unset or blank, the value sent is <c>true</c> if <c>SF_CRL_CACHE_REMOVAL_DELAY</c> supplies the removal delay,
    /// and nothing otherwise. The cleanup interval is not sent.
    /// </remarks>
    internal static readonly DsnParam<bool?> CrlCacheStartCleanup = DsnParam.Forward<bool?>(CoreParams.CrlCacheStartCleanup) with
    {
        ReadHandlers = [new StartCrlCleanupWithEnvironmentRemovalDelay(CrlCacheRemovalDelayFromEnvironment, CrlOnDiskCacheRemovalDelay.Name)],
    };

    /// <summary>Inactivity timeout for result chunk downloads, in seconds. Unset means no timeout in this driver.</summary>
    /// <remarks>When unset or blank, the value sent comes from <c>SF_CHUNK_DOWNLOAD_IDLE_TIMEOUT</c>, in seconds.</remarks>
    internal static readonly DsnParam<long?> ChunkDownloadReadTimeout = DsnParam.Forward<long?>(CoreParams.ChunkDownloadReadTimeout) with
    {
        ReadHandlers = [new EnvironmentSeconds(EnvVars.ChunkDownloadIdleTimeout, EnvironmentFacade.Instance)],
    };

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
    /// <exception cref="ArgumentException">
    /// Thrown when two names or aliases are the same, ignoring case; when a <see cref="DsnParamForwarding.Forwarded"/>
    /// parameter has no <see cref="DsnParam.Core"/>; when a parameter with a <see cref="DsnParam.Core"/> is not named
    /// and aliased as it, or reads a type it does not accept; or when two parameters share a <see cref="DsnParam.Core"/>.
    /// </exception>
    internal DsnParamsRegistry(IEnumerable<DsnParam> parameters)
    {
        _params = [.. parameters];
        var cores = new HashSet<CoreParam>();
        foreach (var param in _params)
        {
            if (param.Core is null)
            {
                if (param.Forwarding == DsnParamForwarding.Forwarded)
                    throw new ArgumentException($"Parameter {param.Name} is forwarded but has no sf_core parameter.", nameof(parameters));

                continue;
            }

            if (!string.Equals(param.Name, param.Core.DotnetName, StringComparison.OrdinalIgnoreCase) || param.Aliases.Count != 0)
                throw new ArgumentException($"Parameter {param.Name} is not named {param.Core.DotnetName} or declares aliases of its own.", nameof(parameters));

            if (!param.Core.Accepts(param.ReadType))
                throw new ArgumentException($"Parameter {param.Name} reads {param.ReadType.Name}, which sf_core's {param.Core.ValueType} parameter {param.Core.CanonicalName} does not accept.", nameof(parameters));

            if (!cores.Add(param.Core))
                throw new ArgumentException($"Two parameters are sent as sf_core parameter {param.Core.CanonicalName}.", nameof(parameters));
        }

        _byName = _params
            .SelectMany(param => param.OtherNames.Prepend(param.Name).Select(name => (Name: name, Param: param)))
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
        ClientTelemetryEnabled,
        ClientTelemetryOptin,
        TelemetryFlushIntervalMs,
        TelemetryFlushSize,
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
        CertRevocationCheckMode,
        EnableCrlDiskCaching,
        EnableCrlInMemoryCaching,
        AllowCertificatesWithoutCrlUrl,
        CrlDownloadTimeout,
        CrlDownloadMaxSize,
        ServicePointConnectionLimit,
        UseProxyEnv,
        MaxPoolSize,
        MinPoolSize,
        ChangedSession,
        WaitingForIdleSessionTimeout,
        ExpirationTimeout,
        PoolingEnabled,
        LoginTimeout,
        AllowNumberOverflowAsString,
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
        RetryBackoffBaseMs,
        RetryBackoffFactor,
        RetryBackoffCapMs,
        RetryBackoffJitter,
        UnsafeSkipConfigFilePermissionsCheck,
        ChunkDownloadReadTimeout,
        HonorSessionTimezone,
    ]);

    /// <summary>The name of the <see cref="ProxyHost"/> parameter.</summary>
    internal static string ProxyHostName => ProxyHost.Name;

    /// <summary>The name of the <see cref="ProxyPort"/> parameter.</summary>
    internal static string ProxyPortName => ProxyPort.Name;

    /// <summary>The name of the <see cref="ProxyUser"/> parameter.</summary>
    internal static string ProxyUserName => ProxyUser.Name;

    /// <summary>The name of the <see cref="ProxyPassword"/> parameter.</summary>
    internal static string ProxyPasswordName => ProxyPassword.Name;

    /// <summary>The name of the <see cref="UseProxyEnv"/> parameter.</summary>
    internal static string UseProxyEnvName => UseProxyEnv.Name;

    /// <summary>The name of the <see cref="RetryExtraStatusCodes"/> parameter.</summary>
    internal static string RetryExtraStatusCodesName => RetryExtraStatusCodes.Name;

    /// <summary>The name of the <see cref="Ssl"/> parameter.</summary>
    internal static string SslName => Ssl.Name;

    /// <summary>The name of the <see cref="PrivateKeyFile"/> parameter.</summary>
    internal static string PrivateKeyFileName => PrivateKeyFile.Name;

    /// <summary>The name of the <see cref="PrivateKey"/> parameter.</summary>
    internal static string PrivateKeyName => PrivateKey.Name;

    /// <summary>The name of the <see cref="PrivateKeyPassword"/> parameter.</summary>
    internal static string PrivateKeyPasswordName => PrivateKeyPassword.Name;

    /// <summary>The name of the <see cref="Authenticator"/> parameter.</summary>
    internal static string AuthenticatorName => Authenticator.Name;

    /// <summary>The name of the <see cref="User"/> parameter.</summary>
    internal static string UserName => User.Name;

    /// <summary>The name of the <see cref="TokenFilePath"/> parameter.</summary>
    internal static string TokenFilePathName => TokenFilePath.Name;

    /// <summary>The name of the <see cref="LoginTimeout"/> parameter.</summary>
    internal static string LoginTimeoutName => LoginTimeout.Name;

    /// <summary>The name of the <see cref="Application"/> parameter.</summary>
    internal static string ApplicationParamName => Application.Name;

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
