namespace Snowflake.Data.Core.Dsn;

/// <summary>The <c>AUTHENTICATOR</c> values the connection rules compare with.</summary>
internal static class Authenticators
{
    internal const string ExternalBrowser = "externalbrowser";
    internal const string OAuthAuthorizationCode = "oauth_authorization_code";
    internal const string OAuthClientCredentials = "oauth_client_credentials";
    internal const string SnowflakeJwt = "snowflake_jwt";
    internal const string UsernamePasswordMfa = "username_password_mfa";
    internal const string WorkloadIdentity = "workload_identity";

    /// <summary>The start of an authenticator that is the URL of an identity provider, such as an Okta endpoint.</summary>
    internal const string IdentityProviderUrlPrefix = "https://";
}
