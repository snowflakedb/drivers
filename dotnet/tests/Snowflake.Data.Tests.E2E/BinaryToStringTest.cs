using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class BinaryToStringTest : IClassFixture<ITFixture>
{
    private const string HexText = "0123456789ABCDEF";

    private static readonly byte[] ExpectedBytes = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    public BinaryToStringTest(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    // Scenario: should encode binary as HEX string by default
    [SnowflakeFact]
    public async Task ShouldEncodeBinaryAsHexStringByDefaultAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // When Query "SELECT X'0123456789ABCDEF' AS bin" is executed
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT X'0123456789ABCDEF' AS bin";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");

        // And bin is converted to string representation
        Assert.Equal(typeof(byte[]), reader.GetFieldType(0));
        Assert.Equal("BINARY", reader.GetDataTypeName(0));
        Assert.Equal(ExpectedBytes, (byte[])reader.GetValue(0));
        var text = reader.GetString(0);
        Assert.False(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected exactly one row");
        // The reads above run on the old driver too; only the hex assertion below is skipped there.
        if (!ResultFormatLane.IsJson)
            Skip.OnOldDriver("BD#binary-get-string-hex", "the old driver returns System.Byte[] for an Arrow result");

        // Then the string should be '0123456789ABCDEF'
        Assert.Equal(HexText, text);
    }
}
