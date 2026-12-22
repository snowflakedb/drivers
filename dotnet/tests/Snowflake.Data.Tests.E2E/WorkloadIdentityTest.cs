using System.Net.Http;
using Snowflake.Data.Configuration;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.WorkloadIdentityTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Collection(WorkloadIdentityCollection.Name)]
[Trait("Category", "E2E")]
public class WorkloadIdentityTest
{
    private const string AwsIssuerRoleArn = "arn:aws:iam::376129840140:role/drivers-wif-automated-tests-with-issuer";
    private const string AwsIssuerUser = "TEST_WIF_E2E_AWS_WITH_ISSUER";
    private const string OidcUser = "TEST_WIF_E2E_OIDC";
    private const string GcpMetadataIdentityUrl =
        "http://169.254.169.254/computeMetadata/v1/instance/service-accounts/default/identity?audience=snowflakecomputing.com";
    private const string ImpersonationPathKey = "workload_impersonation_path";
    private const string RequiresWifVm = "requires a cloud VM with a workload identity; set SNOWFLAKE_TEST_WIF_PROVIDER";

    private readonly ITestOutputHelper _output;

    public WorkloadIdentityTest(ITestOutputHelper output)
    {
        _output = output;
    }

    // Scenario: should authenticate with cloud identity using WIF
    [SnowflakeFact]
    public void ShouldAuthenticateWithCloudIdentityUsingWif()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is configured
        var provider = RequireWifProvider();
        var expectedUser = RequireParameter("SNOWFLAKE_TEST_WIF_USER");
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, null);
        using var connection = CreateConnection(_output, LiveConnectionString("authenticator=WORKLOAD_IDENTITY", $"workload_identity_provider={provider}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, expectedUser);
    }

    // Scenario: should authenticate with WIF using lowercase authenticator
    [SnowflakeFact]
    public void ShouldAuthenticateWithWifUsingLowercaseAuthenticator()
    {
        // Given Authentication is set to workload_identity (lowercase) and a valid provider is configured
        var provider = RequireWifProvider();
        var expectedUser = RequireParameter("SNOWFLAKE_TEST_WIF_USER");
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, null);
        using var connection = CreateConnection(_output, LiveConnectionString("authenticator=workload_identity", $"workload_identity_provider={provider}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, expectedUser);
    }

    // Scenario: should authenticate with WIF using impersonation
    [SnowflakeFact]
    public void ShouldAuthenticateWithWifUsingImpersonation()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_IMPERSONATION_PATH is configured
        var provider = RequireWifProvider();
        if (provider == "AZURE")
            Skip.OnOldDriver("BD#wif-azure-impersonation-single-hop", "the old driver rejects every impersonation path on Azure");
        var impersonationPath = RequireParameter("SNOWFLAKE_TEST_WIF_IMPERSONATION_PATH");
        var expectedUser = RequireParameter("SNOWFLAKE_TEST_WIF_USERNAME_IMPERSONATION");
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, null);
        using var connection = CreateConnection(_output, LiveConnectionString(
            "authenticator=WORKLOAD_IDENTITY",
            $"workload_identity_provider={provider}",
            $"{ImpersonationPathKey}={impersonationPath}"));

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, expectedUser);
    }

    // Scenario: should authenticate AWS WIF using pre-signed GetCallerIdentity by default
    [SnowflakeFact]
    public void ShouldAuthenticateAwsWifUsingPreSignedGetCallerIdentityByDefault()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is AWS
        Skip.When(RequireWifProvider() != "AWS", "requires an AWS VM");
        var expectedUser = RequireParameter("SNOWFLAKE_TEST_WIF_USER");
        var connectionString = LiveConnectionString("authenticator=WORKLOAD_IDENTITY", "workload_identity_provider=AWS");

        // And SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN is not set
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, null);
        using var connection = CreateConnection(_output, connectionString);

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, expectedUser);
    }

    // Scenario: should authenticate AWS WIF using GetWebIdentityToken when opted in
    [SnowflakeFact]
    public void ShouldAuthenticateAwsWifUsingGetWebIdentityTokenWhenOptedIn()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is AWS
        Skip.When(RequireWifProvider() != "AWS", "requires an AWS VM");
        var connectionString = LiveConnectionString(
            "authenticator=WORKLOAD_IDENTITY",
            "workload_identity_provider=AWS",
            $"{ImpersonationPathKey}={AwsIssuerRoleArn}");

        // And SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN is set to true
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, "true");
        using var connection = CreateConnection(_output, connectionString);

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, AwsIssuerUser);
    }

    // Scenario: should authenticate AWS WIF using GetWebIdentityToken when workload_identity_aws_use_outbound_token is true
    [SnowflakeFact]
    public void ShouldAuthenticateAwsWifUsingGetWebIdentityTokenWhenWorkloadIdentityAwsUseOutboundTokenIsTrue()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is AWS
        Skip.When(RequireWifProvider() != "AWS", "requires an AWS VM");
        Skip.OnOldDriver("BD#wif-aws-outbound-token-connection-parameter", "the old driver reads the outbound-token opt-in only from the environment");
        var connectionString = LiveConnectionString(
            "authenticator=WORKLOAD_IDENTITY",
            "workload_identity_provider=AWS",
            $"{ImpersonationPathKey}={AwsIssuerRoleArn}",

            // And workload_identity_aws_use_outbound_token is set to true
            "workload_identity_aws_use_outbound_token=true");

        // And SNOWFLAKE_ENABLE_AWS_WIF_OUTBOUND_TOKEN is not set
        using var _ = ProcessEnvironment.Override(EnvVars.EnableAwsWifOutboundToken.Name, null);
        using var connection = CreateConnection(_output, connectionString);

        // When Trying to Connect
        connection.Open();

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, AwsIssuerUser);
    }

    // Scenario: should fail WORKLOAD_IDENTITY when provider is missing
    [SnowflakeFact]
    public void ShouldFailWorkloadIdentityWhenProviderIsMissing()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY but WORKLOAD_IDENTITY_PROVIDER is absent
        using var connection = CreateConnection(_output, ValidationConnectionString());

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.MissingParameter);

        // Then Connection fails with a missing-parameter error citing workload_identity_provider
        AssertMessageContains(exception, "workload_identity_provider");
        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "Required property workload_identity_provider is not provided");
        else
            AssertMessageContains(exception, "Required property WORKLOAD_IDENTITY_PROVIDER is not provided");
    }

    // Scenario: should fail WORKLOAD_IDENTITY when provider is an invalid value
    [SnowflakeFact]
    public void ShouldFailWorkloadIdentityWhenProviderIsAnInvalidValue()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is an invalid value
        using var connection = CreateConnection(_output, ValidationConnectionString("workload_identity_provider=INVALID_CLOUD"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);

        // Then Connection fails with an invalid-parameter error citing workload_identity_provider
        AssertMessageContains(exception, "workload_identity_provider");
        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "Invalid workload_identity_provider 'INVALID_CLOUD'. Allowed values: AWS, AZURE, GCP, OIDC");
        else
            AssertMessageContains(exception, "Unknown value of workload_identity_provider parameter");
    }

    // Scenario: should fail OIDC WIF when token is missing
    [SnowflakeFact]
    public void ShouldFailOidcWifWhenTokenIsMissing()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is OIDC but token is absent
        using var connection = CreateConnection(_output, ValidationConnectionString("workload_identity_provider=OIDC"));

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.MissingParameter);

        // Then Connection fails with a missing-parameter error citing token
        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "Required property token is not provided");
        else
            AssertMessageContains(exception, "Required property TOKEN is not provided");
    }

    // Scenario: should fail OIDC WIF when token is malformed
    [SnowflakeFact]
    public void ShouldFailOidcWifWhenTokenIsMalformed()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is OIDC
        var oidcConnectionString = ValidationConnectionString("workload_identity_provider=OIDC");

        // And Token is set to a malformed value that is not a valid JWT
        using var connection = CreateConnection(_output, $"{oidcConnectionString};token=not-a-valid-jwt");

        // When Trying to Connect
        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        // Then Connection fails with an attestation error indicating a malformed token
        AssertMessageContains(exception, "attestation");
        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "OIDC attestation failed");
        else
            AssertMessageContains(exception, "Failed to parse a token for OIDC workload identity federation");
    }

    // Scenario: should authenticate OIDC WIF using a GCP metadata identity token
    [SnowflakeFact]
    public async Task ShouldAuthenticateOidcWifUsingAGcpMetadataIdentityTokenAsync()
    {
        // Given Authentication is set to WORKLOAD_IDENTITY and WORKLOAD_IDENTITY_PROVIDER is OIDC
        Skip.When(RequireWifProvider() != "GCP", "requires a GCP VM");

        // And A GCP metadata identity token is supplied for the snowflakecomputing.com audience
        var token = await FetchGcpMetadataIdentityTokenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var connection = CreateConnection(_output, LiveConnectionString("authenticator=WORKLOAD_IDENTITY", "workload_identity_provider=OIDC", $"token={token}"));

        // When Trying to Connect
        await connection.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        // Then Login is successful and a simple query can be executed
        AssertLoggedInAs(connection, OidcUser);
    }

    private string LiveConnectionString(params string[] settings)
    {
        var entraResource = ParametersReader.Get("SNOWFLAKE_TEST_WIF_ENTRA_RESOURCE");
        // The outbound-token opt-in is read from the environment at login, so no test reuses a pooled session.
        var common = new List<string>
        {
            $"account={RequireParameter("SNOWFLAKE_TEST_WIF_ACCOUNT")}",
            $"host={RequireParameter("SNOWFLAKE_TEST_HOST")}",
            "poolingEnabled=false",
        };
        if (!string.IsNullOrEmpty(entraResource))
            common.Add($"workload_identity_entra_resource={entraResource}");
        return string.Join(";", common.Concat(settings));
    }

    private string RequireWifProvider()
    {
        ParametersReader.Init(_output);
        var provider = ParametersReader.Get("SNOWFLAKE_TEST_WIF_PROVIDER");
        Skip.When(string.IsNullOrEmpty(provider), RequiresWifVm);
        return provider!.ToUpperInvariant();
    }

    private string RequireParameter(string name)
    {
        ParametersReader.Init(_output);
        var value = ParametersReader.Get(name);
        Assert.False(string.IsNullOrEmpty(value), $"{name} is not set");
        return value!;
    }

    private static void AssertLoggedInAs(ISnowflakeDbConnection connection, string expectedUser)
    {
        Assert.Equal(ConnectionState.Open, connection.State);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT CURRENT_USER()";
        Assert.Equal(expectedUser, command.ExecuteScalar());
    }

    private static async Task<string> FetchGcpMetadataIdentityTokenAsync(CancellationToken cancellationToken)
    {
        using var client = new HttpClient();
        using var request = new HttpRequestMessage(HttpMethod.Get, GcpMetadataIdentityUrl);
        request.Headers.Add("Metadata-Flavor", "Google");
        using var response = await client.SendAsync(request, cancellationToken).ConfigureAwait(false);
        response.EnsureSuccessStatusCode();
        var token = (await response.Content.ReadAsStringAsync().ConfigureAwait(false)).Trim();
        Assert.False(string.IsNullOrEmpty(token), "the GCP metadata server returned an empty identity token");
        return token;
    }
}
