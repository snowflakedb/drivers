using System.Data;
using System.Data.Common;
using Snowflake.Data.Client;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class HonorSessionTimezoneTest : IClassFixture<ITFixture>
{
    private const int OldDriverInternalError = 270001;
    private const int InvalidConnectionString = 270008;

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    public HonorSessionTimezoneTest(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    [SnowflakeFact]
    public async Task TimestampLtzIsInTheLocalTimeZoneWhenHonorSessionTimezoneIsFalseAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var instant = new DateTimeOffset(2024, 1, 15, 10, 30, 0, TimeSpan.Zero);
        var expected = instant.ToOffset(TimeZoneInfo.Local.GetUtcOffset(instant));

        // Given a connection with HonorSessionTimezone=false and the session TIMEZONE Asia/Kathmandu
        using var connection = CreateConnection("false");
        await connection.OpenAsync(ct).ConfigureAwait(false);
        using var alter = connection.CreateCommand();
        alter.CommandText = "ALTER SESSION SET TIMEZONE = 'Asia/Kathmandu'";
        await alter.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // When a TIMESTAMP_LTZ value is read with GetValue
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT '2024-01-15 10:30:00 +00:00'::TIMESTAMP_LTZ(0)";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        var value = Assert.IsType<DateTimeOffset>(reader.GetValue(0));

        // Then the value is the instant at the machine's local offset for it
        Assert.Equal(expected, value);
        Assert.Equal(expected.Offset, value.Offset);
    }

    [SnowflakeTheory]
    [InlineData("yes")]
    [InlineData("ture")]
    public async Task OpenFailsForAnInvalidValueAsync(string value)
    {
        var ct = TestContext.Current.CancellationToken;

        // Given a connection string with HonorSessionTimezone set to a value that is not a boolean
        using var connection = CreateConnection(value);

        // When the connection is opened
        var exception = await Assert.ThrowsAnyAsync<DbException>(() => connection.OpenAsync(ct)).ConfigureAwait(false);

        // Then Open fails on both drivers, with an invalid connection string error on the new driver
        if (BehaviorDifference.NewDriverOnly("BD#honor-session-timezone-invalid-value-error-code"))
            Assert.Equal(InvalidConnectionString, Assert.IsType<SnowflakeConfigurationException>(exception).ErrorCode);
        else
            Assert.Equal(OldDriverInternalError, exception.ErrorCode);
    }

    [SnowflakeFact]
    public async Task OneIsAcceptedAsTrueAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given a connection string with HonorSessionTimezone=1
        using var connection = CreateConnection("1");

        // When the connection is opened
        var open = () => connection.OpenAsync(ct);

        // Then the new driver opens it, and the old driver fails
        if (BehaviorDifference.NewDriverOnly("BD#boolean-values-accept-1-0-on-off"))
        {
            await open().ConfigureAwait(false);
            Assert.Equal(ConnectionState.Open, connection.State);
        }
        else
        {
            var exception = await Assert.ThrowsAnyAsync<DbException>(open).ConfigureAwait(false);
            Assert.Equal(OldDriverInternalError, exception.ErrorCode);
        }
    }

    private ISnowflakeDbConnection CreateConnection(string honorSessionTimezone)
    {
        var baseConnectionString = _fixture.Factory.Create(_output).ConnectionString;
        return _fixture.Factory.Create(_output, $"{baseConnectionString};HonorSessionTimezone={honorSessionTimezone}");
    }
}
