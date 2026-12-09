using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class OAuthPoolingNeedsUserTest
{
    private const string Message =
        "You cannot enable pooling for oauth authorization code authentication without specifying a user in the connection string.";

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    public OAuthPoolingNeedsUserTest()
    {
        _store.SetValue("account", "myacc");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("oauth_authorization_code", "true", null, false)]
    [InlineData("OAUTH_AUTHORIZATION_CODE", "TRUE", "", false)]
    [InlineData("oauth_authorization_code", "true", "alice", true)]
    [InlineData("oauth_authorization_code", "false", null, true)]
    [InlineData("oauth_authorization_code", null, null, true)]
    [InlineData("oauth_authorization_code", "", null, true)]
    [InlineData("externalbrowser", "true", null, true)]
    [InlineData(null, "true", null, true)]
    public void RejectsExplicitlyEnabledPoolingOfOAuthAuthorizationCodeWithoutUser(
        string? authenticator, string? pooling, string? user, bool accepted)
    {
        Set("AUTHENTICATOR", authenticator);
        Set("POOLINGENABLED", pooling);
        Set("USER", user);

        string[] expected = accepted ? [] : [Message];

        Assert.Equal(expected, Failures(DsnParamsRegistry.Authenticator).Select(failure => Assert.Single(failure.Args)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ViolationIsInvalidConnectionStringReportedOncePerTableValidation()
    {
        Set("AUTHENTICATOR", "oauth_authorization_code");
        Set("POOLINGENABLED", "true");
        var failure = Assert.Single(DsnValidator.Instance.RunValidators(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal(Message, Assert.Single(failure.Args));
    }

    private List<SnowflakeDriverException> Failures<T>(DsnParam<T> param)
    {
        var failures = new List<SnowflakeDriverException>();
        _store.TryRead(param, out _, failures);
        return failures;
    }

    private void Set(string key, string? value)
    {
        if (value is not null)
            _store.SetValue(key, value);
    }
}
