using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class NotAboveRetryTimeoutTest
{
    private const int ConnectionTimeoutCappedByRetryTimeoutEventId = 2016;

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly DsnParamStore _store;
    private readonly DsnParamContext _context;

    public NotAboveRetryTimeoutTest()
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        _store = new DsnParamStore(_logger);
        _context = new DsnParamContext(DsnParamsRegistry.ConnectionTimeout.Name, null, _logger);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("400", 600, 400)]
    [InlineData("100", 600, 300)]
    [InlineData(null, 600, 300)]
    public void ConnectionTimeoutAboveRetryTimeoutIsLowered(string? retryTimeout, int connectionSeconds, int expectedSeconds)
    {
        if (retryTimeout is not null)
            _store.SetValue("retry_timeout", retryTimeout);

        var read = NotAboveRetryTimeout.Instance.OnRead(_context, _store, TimeSpan.FromSeconds(connectionSeconds));

        Assert.Equal(TimeSpan.FromSeconds(expectedSeconds), read);
        AssertCappedLogged(1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("400", 400)]
    [InlineData("400", 100)]
    [InlineData("0", 600)]
    [InlineData("-1", 600)]
    [InlineData("1h", 600)]
    public void ConnectionTimeoutIsKeptUnlessRetryTimeoutIsFiniteAndLower(string retryTimeout, int connectionSeconds)
    {
        _store.SetValue("retry_timeout", retryTimeout);

        var read = NotAboveRetryTimeout.Instance.OnRead(_context, _store, TimeSpan.FromSeconds(connectionSeconds));

        Assert.Equal(TimeSpan.FromSeconds(connectionSeconds), read);
        AssertCappedLogged(0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InfiniteConnectionTimeoutIsKept()
    {
        _store.SetValue("retry_timeout", "400");

        var read = NotAboveRetryTimeout.Instance.OnRead(_context, _store, Timeout.InfiniteTimeSpan);

        Assert.Equal(Timeout.InfiniteTimeSpan, read);
        AssertCappedLogged(0);
    }

    private void AssertCappedLogged(int times) =>
        _logger.Received(times).Log(
            LogLevel.Warning,
            Arg.Is<EventId>(id => id.Id == ConnectionTimeoutCappedByRetryTimeoutEventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
}
