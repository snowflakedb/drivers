using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Core;

namespace Snowflake.Data.Tests.Unit.Core;

[Trait("Category", "Unit")]
public sealed class ResultSetInterpreterTest
{
    private static readonly ConnectionHandle ConnHandle = new() { Id = 2, Magic = 202 };

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(0L, 0)]
    [InlineData(1L, 1)]
    [InlineData(5L, 5)]
    [InlineData((long)int.MaxValue, int.MaxValue)]
    [InlineData(int.MaxValue + 1L, -1)]
    [InlineData(long.MaxValue, -1)]
    [InlineData(-1L, -1)]
    [InlineData(long.MinValue, -1)]
    public void ReportedCountIsUsedWhenItFitsInAnInt(long rowsAffected, int expected)
    {
        var interpreter = ResultSetInterpreter.Create(new ResultSetDescriptor { RowsAffected = rowsAffected });

        Assert.Equal(expected, interpreter.CalculateUpdateCount());
        Assert.Equal(expected, interpreter.CalculateRecordsAffected());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingCountIsZeroForUpdatesAndMinusOneForRecordsAffected()
    {
        var interpreter = ResultSetInterpreter.Create(new ResultSetDescriptor());

        Assert.Equal(0, interpreter.CalculateUpdateCount());
        Assert.Equal(-1, interpreter.CalculateRecordsAffected());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnExactMatchWinsOverAnEarlierCaseInsensitiveOne()
    {
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TextColumn("name"), UnitBatches.TextColumn("NAME"), UnitBatches.TextColumn("Other")));

        Assert.True(interpreter.TryGetOrdinal("name", out var lower));
        Assert.True(interpreter.TryGetOrdinal("NAME", out var upper));
        Assert.Equal(0, lower);
        Assert.Equal(1, upper);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WithoutAnExactMatchTheFirstCaseInsensitiveMatchWins()
    {
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TextColumn("name"), UnitBatches.TextColumn("NAME"), UnitBatches.TextColumn("Other")));

        Assert.True(interpreter.TryGetOrdinal("Name", out var mixed));
        Assert.True(interpreter.TryGetOrdinal("OTHER", out var other));
        Assert.Equal(0, mixed);
        Assert.Equal(2, other);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AMissingNameIsNotFound()
    {
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TextColumn("ID")));

        Assert.False(interpreter.TryGetOrdinal("missing", out var ordinal));
        Assert.Equal(-1, ordinal);
        Assert.False(ResultSetInterpreter.Create(UnitBatches.Descriptor()).TryGetOrdinal("ID", out _));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    public async Task SessionTimeZoneIsLocalWithoutAskingCoreWhenItIsNotNeededAsync(bool honorSessionTimezone, bool hasTimestampLtz)
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone);
        var ltzOrTz = hasTimestampLtz ? UnitBatches.TimestampLtzColumn("C2") : UnitBatches.TimestampTzColumn("C2");
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.FixedColumn(), ltzOrTz));

        var timeZone = await interpreter.SessionTimeZoneAsync(connection, driver, CancellationToken.None).ConfigureAwait(false);

        // Value equality (id and adjustment rules), not reference identity: TimeZoneConverter's type
        // initializer calls TimeZoneInfo.ClearCachedData() today, so the first TZConvert call in the
        // process, from this test or one running in parallel, replaces the TimeZoneInfo.Local instance.
        Assert.Equal(TimeZoneInfo.Local, timeZone);
        _ = driver.DidNotReceiveWithAnyArgs().ConnectionGetParameterAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task SessionTimeZoneIsTheTimezoneParameterOfTheSessionAsync()
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: true);
        SessionTimeZoneIs(driver, new ConfigSetting { StringValue = "Asia/Kathmandu" });
        using var cancellation = new CancellationTokenSource();
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TimestampLtzColumn()));

        var timeZone = await interpreter.SessionTimeZoneAsync(connection, driver, cancellation.Token).ConfigureAwait(false);

        Assert.Equal(TimeSpan.FromMinutes(5 * 60 + 45), timeZone.BaseUtcOffset);
        _ = driver.Received(1).ConnectionGetParameterAsync(
            Arg.Is<ConnectionGetParameterRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.Key == "TIMEZONE"),
            cancellation.Token);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("")]
    [InlineData("Not/AZone")]
    public async Task SessionTimeZoneFallsBackToLocalForAnUnusableNameAsync(string name)
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: true);
        SessionTimeZoneIs(driver, new ConfigSetting { StringValue = name });
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TimestampLtzColumn()));

        Assert.Equal(TimeZoneInfo.Local, await interpreter.SessionTimeZoneAsync(connection, driver, CancellationToken.None).ConfigureAwait(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task SessionTimeZoneIsLocalWhenTheParameterIsNotAStringAsync()
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: true);
        SessionTimeZoneIs(driver, new ConfigSetting { IntValue = 3 });
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TimestampLtzColumn()));

        Assert.Equal(TimeZoneInfo.Local, await interpreter.SessionTimeZoneAsync(connection, driver, CancellationToken.None).ConfigureAwait(false));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task SessionTimeZoneOnAClosedConnectionThrowsWithoutCallingCoreAsync()
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: true);
        connection.ConnHandle.Returns((ConnectionHandle?)null);
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.TimestampLtzColumn()));

        var exception = await Assert.ThrowsAsync<SnowflakeDriverException>(() => interpreter.SessionTimeZoneAsync(connection, driver, CancellationToken.None)).ConfigureAwait(false);

        Assert.Equal(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, exception.Error);
        Assert.Empty(driver.ReceivedCalls());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task DateOutputFormatIsNullWithoutAskingCoreWhenTheResultHasNoDateAsync()
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: true);
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.FixedColumn(), UnitBatches.TimestampNtzColumn("C2")));

        Assert.Null(await interpreter.DateOutputFormatAsync(connection, driver, CancellationToken.None).ConfigureAwait(false));
        _ = driver.DidNotReceiveWithAnyArgs().ConnectionGetParameterAsync(default!, default);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task DateOutputFormatIsTheDateOutputFormatParameterOfTheSessionAsync()
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: false);
        driver.ConnectionGetParameterAsync(Arg.Any<ConnectionGetParameterRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = new ConfigSetting { StringValue = "DD-MON-YYYY" } });
        using var cancellation = new CancellationTokenSource();
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.FixedColumn(), UnitBatches.DateColumn("C2")));

        var format = await interpreter.DateOutputFormatAsync(connection, driver, cancellation.Token).ConfigureAwait(false);

        Assert.Equal("DD-MON-YYYY", format);
        _ = driver.Received(1).ConnectionGetParameterAsync(
            Arg.Is<ConnectionGetParameterRequest>(request => request.ConnHandle.Equals(ConnHandle) && request.Key == "DATE_OUTPUT_FORMAT"),
            cancellation.Token);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    public async Task DateOutputFormatIsNullWhenTheSessionHasNoneAsync(string? format)
    {
        var (connection, driver) = SessionTimeZoneFixtures(honorSessionTimezone: false);
        driver.ConnectionGetParameterAsync(Arg.Any<ConnectionGetParameterRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = format is null ? null : new ConfigSetting { StringValue = format } });
        var interpreter = ResultSetInterpreter.Create(UnitBatches.Descriptor(UnitBatches.DateColumn()));

        Assert.Null(await interpreter.DateOutputFormatAsync(connection, driver, CancellationToken.None).ConfigureAwait(false));
    }

    private static (IConnectionHandleWrapper Connection, IDatabaseDriverService Driver) SessionTimeZoneFixtures(bool honorSessionTimezone)
    {
        var connection = Substitute.For<IConnectionHandleWrapper>();
        connection.ConnHandle.Returns(ConnHandle);
        connection.HonorSessionTimezone.Returns(honorSessionTimezone);
        return (connection, Substitute.For<IDatabaseDriverService>());
    }

    private static void SessionTimeZoneIs(IDatabaseDriverService driver, ConfigSetting setting) =>
        driver.ConnectionGetParameterAsync(Arg.Any<ConnectionGetParameterRequest>(), Arg.Any<CancellationToken>())
            .Returns(new ConnectionGetParameterResponse { TypedValue = setting });
}
