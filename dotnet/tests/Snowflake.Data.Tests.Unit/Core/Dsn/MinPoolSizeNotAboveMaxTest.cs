using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class MinPoolSizeNotAboveMaxTest
{
    private const string Message = "MinPoolSize cannot be greater than MaxPoolSize.";

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    public MinPoolSizeNotAboveMaxTest()
    {
        _store.SetValue("account", "myacc");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1", "5", true)]
    [InlineData("5", "5", true)]
    [InlineData("6", "5", false)]
    public void MinimumAboveMaximumIsRejected(string min, string max, bool accepted)
    {
        _store.SetValue("MINPOOLSIZE", min);
        _store.SetValue("MAXPOOLSIZE", max);

        var failures = new List<SnowflakeDriverException>();
        string[] expected = accepted ? [] : [Message];

        Assert.Equal(accepted, _store.TryRead(DsnParamsRegistry.MinPoolSize, out _, failures));
        Assert.Equal(expected, failures.Select(failure => Assert.Single(failure.Args)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MinimumIsCheckedAgainstDefaultMaximum()
    {
        _store.SetValue("MINPOOLSIZE", "11");
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(DsnParamsRegistry.MinPoolSize, out _, failures));

        var failure = Assert.Single(failures);
        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal(Message, Assert.Single(failure.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnparsedMaximumSkipsCheck()
    {
        _store.SetValue("MINPOOLSIZE", "9");
        _store.SetValue("MAXPOOLSIZE", "five");
        var failures = new List<SnowflakeDriverException>();

        Assert.True(_store.TryRead(DsnParamsRegistry.MinPoolSize, out var min, failures));

        Assert.Equal(9, min);
        Assert.Empty(failures);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void BrokenOrderIsReportedOncePerTableValidation()
    {
        _store.SetValue("MINPOOLSIZE", "5");
        _store.SetValue("MAXPOOLSIZE", "4");

        var failure = Assert.Single(DsnValidator.Instance.RunValidators(_store));

        Assert.Equal(Message, Assert.Single(failure.Args));
    }
}
