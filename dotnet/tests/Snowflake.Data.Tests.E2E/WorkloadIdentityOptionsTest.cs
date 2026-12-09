using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;
using static Snowflake.Data.Tests.E2E.WorkloadIdentityTestSupport;

namespace Snowflake.Data.Tests.E2E;

[Collection(WorkloadIdentityCollection.Name)]
[Trait("Category", "E2E")]
public class WorkloadIdentityOptionsTest
{
    private const string MalformedToken = "not-a-valid-jwt";
    private const string StructurallyValidToken = "e30.eyJzdWIiOiJzdmMifQ.c2ln";

    private readonly ITestOutputHelper _output;

    public WorkloadIdentityOptionsTest(ITestOutputHelper output)
    {
        _output = output;
    }

    [SnowflakeFact]
    public void ShouldRejectImpersonationPathWithOidcProvider()
    {
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "workload_identity_provider=OIDC",
            $"token={MalformedToken}",
            "workload_impersonation_path=svc@project.iam.gserviceaccount.com"));

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);

        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "workload_identity_impersonation_path is currently only supported for GCP, AWS, and AZURE");
        else
            AssertMessageContains(exception, "Impersonation is not supported for OIDC workload identity provider");
    }

    [SnowflakeFact(SkipCondition.RunOnlyOnCloudAWS)]
    public void ShouldRejectStsHostWithNonAwsProvider()
    {
        using var connection = CreateConnection(_output, ValidationConnectionString(
            "workload_identity_provider=OIDC",
            $"token={MalformedToken}",
            "workload_identity_host=sts.us-east-1.amazonaws.com"));

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.InvalidParameterValue);

        if (BehaviorDifference.NewDriverOnly("BD#wif-validation-error-messages"))
            AssertMessageContains(exception, "wif_host is supported only for AWS");
        else
            AssertMessageContains(exception, "WORKLOAD_IDENTITY_HOST is supported only for the AWS workload identity provider");
    }

    [SnowflakeFact]
    public void ShouldRefuseAttestationForUnrecognizedHost()
    {
        using var connection = CreateConnection(
            _output,
            $"account=wiftest;host=127.0.0.1;authenticator=WORKLOAD_IDENTITY;workload_identity_provider=OIDC;token={StructurallyValidToken}");

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        AssertMessageContains(exception, "127.0.0.1");
        if (BehaviorDifference.NewDriverOnly("BD#wif-disallowed-host-error-message"))
            AssertMessageContains(exception, "Refusing to send a Workload Identity attestation to '127.0.0.1'");
        else
            AssertMessageContains(exception, "recognized Snowflake host");
    }

    [SnowflakeFact]
    public void ShouldReadOidcTokenFromTokenFilePath()
    {
        using var tokenFile = new TemporaryFile(MalformedToken);
        using var connection = CreateConnection(_output, ValidationConnectionString("workload_identity_provider=OIDC", $"token_file_path={tokenFile.Path}"));

        var exception = ConnectionOpenAssert.Throws(connection.Open, ConnectionFailureKind.AuthenticationError);

        if (BehaviorDifference.NewDriverOnly("BD#wif-oidc-token-file-path"))
            AssertMessageContains(exception, "OIDC attestation failed");
        else
            AssertMessageContains(exception, "Required property TOKEN is not provided");
    }
}
