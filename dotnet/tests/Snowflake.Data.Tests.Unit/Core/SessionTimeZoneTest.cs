using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Tests.Utilities;
using TimeZoneConverter;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class SessionTimeZoneTest
{
    private readonly ILogger _logger = Substitute.For<ILogger>();

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("America/Los_Angeles")]
    [InlineData(" America/Los_Angeles ")]
    [InlineData("Pacific Standard Time")]
    public void IanaAndWindowsNamesResolve(string name)
    {
        var expected = TZConvert.GetTimeZoneInfo("America/Los_Angeles");

        var resolved = SessionTimeZone.Resolve(name, _logger);

        Assert.Equal(expected.GetUtcOffset(new DateTime(2024, 1, 15)), resolved.GetUtcOffset(new DateTime(2024, 1, 15)));
        Assert.Equal(expected.GetUtcOffset(new DateTime(2024, 7, 1)), resolved.GetUtcOffset(new DateTime(2024, 7, 1)));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("  ")]
    public void MissingNameIsTheLocalTimeZone(string? name)
    {
        var resolved = SessionTimeZone.Resolve(name, _logger);

        // Value equality (id and adjustment rules), not reference identity: TimeZoneConverter's type
        // initializer calls TimeZoneInfo.ClearCachedData() today, so the first TZConvert call in the
        // process, from this test or one running in parallel, replaces the TimeZoneInfo.Local instance.
        Assert.Equal(TimeZoneInfo.Local, resolved);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnknownNameIsTheLocalTimeZoneWithAWarning()
    {
        var resolved = SessionTimeZone.Resolve("Mars/Olympus_Mons", _logger);

        Assert.Equal(TimeZoneInfo.Local, resolved);

        var call = Assert.Single(_logger.ReceivedCalls(), received => received.GetMethodInfo().Name == nameof(ILogger.Log));
        Assert.Equal(LogLevel.Warning, call.GetArguments()[0]);
    }
}
