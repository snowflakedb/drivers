using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class HonorSessionTimezoneParamTest
{
    private readonly DsnHandler _handler = new(NullLogger.Instance);
    private readonly DsnParamStore _store = new(NullLogger.Instance);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;HonorSessionTimezone=true", true)]
    [InlineData("account=a;honorsessiontimezone=TRUE", true)]
    [InlineData("account=a;HonorSessionTimezone= True ", true)]
    [InlineData("account=a;HonorSessionTimezone=1", true)]
    [InlineData("account=a;HonorSessionTimezone=on", true)]
    [InlineData("account=a;HonorSessionTimezone=false", false)]
    [InlineData("account=a;HonorSessionTimezone=0", false)]
    [InlineData("account=a;HonorSessionTimezone=", false)]
    [InlineData("account=a", false)]
    public void HonorSessionTimezoneReadsBooleanTokensAndIsFalseWhenEmptyOrAbsent(string connectionString, bool expected)
    {
        _handler.Load(connectionString, _store);

        Assert.Equal(expected, _handler.Resolve(_store).Read(DsnParamsRegistry.HonorSessionTimezone));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("ture")]
    public void HonorSessionTimezoneOtherThanABooleanTokenIsAnInvalidConnectionString(string value)
    {
        _handler.Load($"account=a;HonorSessionTimezone={value}", _store);

        var exception = Assert.Throws<SnowflakeDriverException>(() => _handler.ToCoreOptions(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HonorSessionTimezoneIsNotPassedToTheCore()
    {
        _handler.Load("account=a;HonorSessionTimezone=true;timezone=UTC", _store);

        var options = _handler.ToCoreOptions(_store);

        Assert.DoesNotContain(options.Keys, key => key.Equals("HonorSessionTimezone", StringComparison.OrdinalIgnoreCase));
        Assert.Equal("UTC", options["TIMEZONE"].StringValue);
    }
}
