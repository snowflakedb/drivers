extern alias OldDriver;
using System.Data.Common;
using Snowflake.Data.Tests.Compatibility;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class SessionParametersTest : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    public SessionParametersTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: should forward unrecognized connection option as session parameter
    [SnowflakeFact]
    public async Task ShouldForwardUnrecognizedConnectionOptionAsSessionParameterAsync()
    {
        Skip.OnOldDriver("BD#unrecognized-connection-options-forwarded-as-session-parameters", "the old driver ignores connection string keys that are not connection properties");
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in with connection option TIMEZONE set to "Europe/Warsaw"
        using var connection = Fixture.Factory.Create(Output);
        connection.ConnectionString += ";TIMEZONE=Europe/Warsaw";
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SHOW PARAMETERS LIKE 'TIMEZONE'" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'TIMEZONE'";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the session parameter value should be "Europe/Warsaw"
        Assert.Equal("Europe/Warsaw", await ReadSingleParameterValueAsync(reader, ct).ConfigureAwait(false));
    }

    // Scenario: should enable session keep-alive via connection string
    [SnowflakeFact]
    public async Task ShouldEnableSessionKeepAliveViaConnectionStringAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in with connection option CLIENT_SESSION_KEEP_ALIVE set to "true"
        using var connection = Fixture.Factory.Create(Output);
        connection.ConnectionString += ";CLIENT_SESSION_KEEP_ALIVE=true";
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SHOW PARAMETERS LIKE 'CLIENT_SESSION_KEEP_ALIVE'" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'CLIENT_SESSION_KEEP_ALIVE'";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the session parameter value should be "true"
        Assert.Equal("true", await ReadSingleParameterValueAsync(reader, ct).ConfigureAwait(false));
    }

    // Scenario: should set heartbeat frequency via connection string
    [SnowflakeFact]
    public async Task ShouldSetHeartbeatFrequencyViaConnectionStringAsync()
    {
        Skip.OnOldDriver("BD#unrecognized-connection-options-forwarded-as-session-parameters", "the old driver ignores connection string keys that are not connection properties");
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in with CLIENT_SESSION_KEEP_ALIVE=true and CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY=1800
        using var connection = Fixture.Factory.Create(Output);
        connection.ConnectionString += ";CLIENT_SESSION_KEEP_ALIVE=true;CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY=1800";
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SHOW PARAMETERS LIKE 'CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY'" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'CLIENT_SESSION_KEEP_ALIVE_HEARTBEAT_FREQUENCY'";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the session parameter value reflects the configured frequency
        Assert.Equal("1800", await ReadSingleParameterValueAsync(reader, ct).ConfigureAwait(false));
    }

    // Scenario: should set CLIENT_PREFETCH_THREADS via connection string
    [SnowflakeFact]
    public async Task ShouldSetClientPrefetchThreadsViaConnectionStringAsync()
    {
        Skip.OnOldDriver("BD#unrecognized-connection-options-forwarded-as-session-parameters", "the old driver ignores connection string keys that are not connection properties");
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in with connection option CLIENT_PREFETCH_THREADS set to 5
        using var connection = Fixture.Factory.Create(Output);
        connection.ConnectionString += ";CLIENT_PREFETCH_THREADS=5";
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SHOW PARAMETERS LIKE 'CLIENT_PREFETCH_THREADS'" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'CLIENT_PREFETCH_THREADS'";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);

        // Then the session parameter value should be "5"
        Assert.Equal("5", await ReadSingleParameterValueAsync(reader, ct).ConfigureAwait(false));
    }

    // Scenario: should set CLIENT_PREFETCH_THREADS via ALTER SESSION
    [SnowflakeFact]
    public async Task ShouldSetClientPrefetchThreadsViaAlterSessionAsync()
    {
        var ct = TestContext.Current.CancellationToken;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When CLIENT_PREFETCH_THREADS is set to 7 with ALTER SESSION
        using var alterCmd = connection.CreateCommand();
        alterCmd.CommandText = "ALTER SESSION SET CLIENT_PREFETCH_THREADS = 7";
        await alterCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

        // Then the session parameter value should be "7"
        using var showCmd = connection.CreateCommand();
        showCmd.CommandText = "SHOW PARAMETERS LIKE 'CLIENT_PREFETCH_THREADS'";
        using var reader = await showCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.Equal("7", await ReadSingleParameterValueAsync(reader, ct).ConfigureAwait(false));
    }

    // Scenario: should reject non-boolean session parameter values
    [SnowflakeTheory]
    [InlineData("AUTOCOMMIT", "1")]
    [InlineData("AUTOCOMMIT", "'1'")]
    [InlineData("AUTOCOMMIT", "'on'")]
    [InlineData("AUTOCOMMIT", "'yes'")]
    [InlineData("ODBC_TREAT_DECIMAL_AS_INT", "1")]
    [InlineData("ODBC_TREAT_DECIMAL_AS_INT", "'1'")]
    [InlineData("ODBC_TREAT_DECIMAL_AS_INT", "'on'")]
    [InlineData("ODBC_TREAT_DECIMAL_AS_INT", "'yes'")]
    [InlineData("ODBC_TREAT_BIG_NUMBER_AS_STRING", "1")]
    [InlineData("ODBC_TREAT_BIG_NUMBER_AS_STRING", "'1'")]
    [InlineData("ODBC_TREAT_BIG_NUMBER_AS_STRING", "'on'")]
    [InlineData("ODBC_TREAT_BIG_NUMBER_AS_STRING", "'yes'")]
    public async Task ShouldRejectNonBooleanSessionParameterValuesAsync(string parameter, string value)
    {
        Skip.FutureMilestone("Query errors surface as NotImplementedException because SnowflakeDbException is not implemented (SNOW-4382591)");
        var ct = TestContext.Current.CancellationToken;
        const int invalidParameterValueErrorCode = 1008;

        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When ALTER SESSION sets <parameter> to <value>
        using var cmd = connection.CreateCommand();
        cmd.CommandText = $"ALTER SESSION SET {parameter} = {value}";
        var exception = await Record.ExceptionAsync(async () => await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false)).ConfigureAwait(false);

        // Then the statement should fail with SQL_ERROR
        var dbException = Assert.IsAssignableFrom<DbException>(exception);
        AssertIsSnowflakeDbException(dbException);
        Assert.Equal(invalidParameterValueErrorCode, dbException.ErrorCode);
    }

    private static void AssertIsSnowflakeDbException(Exception ex)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            Assert.IsType<OldSnowflakeDbException>(ex);
        else
            Assert.IsType<NewSnowflakeDbException>(ex);
    }

    private static async Task<string> ReadSingleParameterValueAsync(DbDataReader reader, CancellationToken cancellationToken)
    {
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected one parameter row");
        var value = reader.GetString(reader.GetOrdinal("value"));
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected exactly one parameter row");
        return value;
    }
}
