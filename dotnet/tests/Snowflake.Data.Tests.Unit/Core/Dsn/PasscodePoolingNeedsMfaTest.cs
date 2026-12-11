using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class PasscodePoolingNeedsMfaTest
{
    private const string Message =
        "Passcode with MinPoolSize feature of connection pool allowed only for username_password_mfa authentication";

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("passcode=123456", false)]
    [InlineData("passcodeInPassword=true", false)]
    [InlineData("passcodeInPassword=TRUE;minPoolSize=1", false)]
    [InlineData("passcode=123456;authenticator=snowflake", false)]
    [InlineData("passcode=123456;authenticator=username_password_mfa", true)]
    [InlineData("passcodeInPassword=true;authenticator=USERNAME_PASSWORD_MFA", true)]
    [InlineData("passcode=123456;minPoolSize=0", true)]
    [InlineData("passcode=123456;poolingEnabled=false", true)]
    [InlineData("passcode=123456;authenticator=externalbrowser", true)]
    [InlineData("passcode=", true)]
    [InlineData("passcodeInPassword=false", true)]
    [InlineData("passcodeInPassword=nope", true)]
    [InlineData("", true)]
    public void RejectsAPasscodeWithAPositiveMinimumUnlessTheAuthenticatorIsMfa(string settings, bool accepted)
    {
        Set(settings);

        string[] expected = accepted ? [] : [Message];

        Assert.Equal(expected, Failures(DsnParamsRegistry.MinPoolSize).Select(failure => Assert.Single(failure.Args)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ViolationIsInvalidConnectionStringWithoutThePasscode()
    {
        Set("passcode=123456");

        var failure = Assert.Single(DsnValidator.Instance.RunValidators(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal(Message, Assert.Single(failure.Args));
        Assert.DoesNotContain("123456", failure.ToString(), StringComparison.Ordinal);
    }

    private List<SnowflakeDriverException> Failures<T>(DsnParam<T> param)
    {
        var failures = new List<SnowflakeDriverException>();
        _store.TryRead(param, out _, failures);
        return failures;
    }

    private void Set(string settings)
    {
        foreach (var setting in settings.Split([';'], StringSplitOptions.RemoveEmptyEntries))
        {
            var separator = setting.IndexOf('=');
            _store.SetValue(setting.Substring(0, separator).ToUpperInvariant(), setting.Substring(separator + 1));
        }
    }
}
